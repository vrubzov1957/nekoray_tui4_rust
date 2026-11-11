//! `zapret://` link codec — the single-strategy transfer format (handbook §1 п.3, §1 п.9, §14.5).
//!
//! ```text
//! zapret://v1/<base64url(deflate(json(spec)))>#<percent-encoded name>
//! ```
//!
//! `JSON + flate2 deflate + base64 (URL-safe)` is the choice fixed by handbook §1 п.3: all three
//! crates were already workspace dependencies, and at the size a strategy actually reaches
//! (metadata only — asset *bytes* are content-addressed and travel separately) the few hundred
//! bytes CBOR would have saved are not observable through a clipboard.
//!
//! The payload is metadata only. Asset bytes never travel in the link: each [`neko_domain::AssetRef`]
//! carries a SHA-256 that the receiving side resolves against its own catalog, and for a whole-group
//! export the non-catalog-pack blobs go into the companion `*.assets.json` (handbook §14.5).
//!
//! # Bounds
//!
//! Both directions are bounded. A hostile link must not be able to make the importer allocate
//! without limit, so the compressed payload is refused above [`MAX_ENCODED_BYTES`] and the
//! decompressor is read through a hard [`MAX_DECOMPRESSED_BYTES`] ceiling — the deflate-bomb case,
//! where a few kilobytes inflate to gigabytes, is caught before the allocation rather than after.
//! The 64 `KiB` decompressed ceiling is the one §1 п.3 names.

use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use neko_domain::{ErrorCode, IR_SCHEMA_VERSION, PublicError, ZapretStrategySpec};
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use std::io::{Read, Write};

/// Scheme and version segment every link starts with.
pub const ZAPRET_URI_PREFIX: &str = "zapret://v1/";

/// Bare scheme, for cheap prefix tests.
pub const ZAPRET_SCHEME: &str = "zapret://";

/// Largest decompressed JSON payload accepted, in bytes (handbook §1 п.3).
pub const MAX_DECOMPRESSED_BYTES: usize = 64 * 1024;

/// Largest base64 payload accepted, in bytes.
///
/// A strategy that compresses to more than this is not a strategy; it is either a mistake or an
/// attempt to make the importer allocate. 4 `MiB` is far above the largest real link.
pub const MAX_ENCODED_BYTES: usize = 4 * 1024 * 1024;

/// `true` when `input` looks like a `zapret://` link.
///
/// Deliberately a prefix test with no allocation, so the shared detector can call it on a
/// multi-megabyte clipboard buffer (handbook §14.1).
#[must_use]
pub fn is_zapret_uri(input: &str) -> bool {
    crate::detector::starts_with_ascii_case_insensitive(input.trim_start(), ZAPRET_SCHEME)
}

/// Encode `spec` as a `zapret://` link.
///
/// The fragment carries the strategy name percent-encoded, purely so a human pasting the link can
/// see what it is; [`decode`] treats the JSON as authoritative.
///
/// # Errors
///
/// Returns [`ErrorCode::Internal`] when the spec cannot be serialized, and
/// [`ErrorCode::InvalidArgument`] when it serializes to more than [`MAX_DECOMPRESSED_BYTES`].
pub fn encode(spec: &ZapretStrategySpec) -> Result<String, PublicError> {
    let json = serde_json::to_vec(spec).map_err(|error| {
        PublicError::new(
            ErrorCode::Internal,
            format!("could not serialize the strategy: {error}"),
        )
    })?;
    if json.len() > MAX_DECOMPRESSED_BYTES {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            format!(
                "strategy serializes to {} bytes, above the {MAX_DECOMPRESSED_BYTES} byte link limit",
                json.len()
            ),
        ));
    }
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::new(9));
    encoder.write_all(&json).map_err(|error| {
        PublicError::new(
            ErrorCode::Internal,
            format!("could not compress the strategy: {error}"),
        )
    })?;
    let compressed = encoder.finish().map_err(|error| {
        PublicError::new(
            ErrorCode::Internal,
            format!("could not compress the strategy: {error}"),
        )
    })?;
    let payload = base64::Engine::encode(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
        &compressed,
    );
    let fragment = utf8_percent_encode(&spec.name, NON_ALPHANUMERIC).to_string();
    Ok(format!("{ZAPRET_URI_PREFIX}{payload}#{fragment}"))
}

/// Decode a `zapret://` link back into the IR.
///
/// # Errors
///
/// Returns [`ErrorCode::ParseFailed`] when the input is not a `zapret://` link, when it declares no
/// version segment, when its payload is not valid URL-safe base64 or valid deflate, when it does
/// not contain a JSON object, or when the JSON does not match the IR schema. Returns
/// [`ErrorCode::ApiIncompatible`] when the link declares a version this build does not know, and
/// [`ErrorCode::InvalidArgument`] when the payload exceeds either size bound.
pub fn decode(input: &str) -> Result<ZapretStrategySpec, PublicError> {
    let trimmed = input.trim();
    let rest = strip_scheme(trimmed)
        .ok_or_else(|| PublicError::new(ErrorCode::ParseFailed, "input is not a zapret:// link"))?;
    let (body, fragment) = match rest.split_once('#') {
        Some((body, fragment)) => (body, Some(fragment)),
        None => (rest, None),
    };
    if body.is_empty() {
        return Err(PublicError::new(
            ErrorCode::ParseFailed,
            "zapret:// link has no version segment",
        ));
    }
    let payload = body.strip_prefix("v1/").ok_or_else(|| {
        let declared = body.split('/').next().unwrap_or(body);
        PublicError::new(
            ErrorCode::ApiIncompatible,
            format!("unsupported zapret:// link version {declared:?}; this build speaks v1"),
        )
    })?;
    if payload.is_empty() {
        return Err(PublicError::new(
            ErrorCode::ParseFailed,
            "zapret:// link has an empty payload",
        ));
    }
    if payload.len() > MAX_ENCODED_BYTES {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            format!(
                "zapret:// payload is {} bytes, above the {MAX_ENCODED_BYTES} byte limit",
                payload.len()
            ),
        ));
    }
    let compressed = base64::Engine::decode(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
        payload.trim_end_matches('='),
    )
    .map_err(|error| {
        PublicError::new(
            ErrorCode::ParseFailed,
            format!("zapret:// payload is not URL-safe base64: {error}"),
        )
    })?;
    let json = inflate_bounded(&compressed)?;
    let spec: ZapretStrategySpec = serde_json::from_slice(&json).map_err(|error| {
        PublicError::new(
            ErrorCode::ParseFailed,
            format!("zapret:// payload is not a strategy IR document: {error}"),
        )
    })?;
    if spec.ir_schema_version != IR_SCHEMA_VERSION {
        return Err(PublicError::new(
            ErrorCode::ApiIncompatible,
            format!(
                "strategy was written with IR schema version {}, this build reads {IR_SCHEMA_VERSION}",
                spec.ir_schema_version
            ),
        ));
    }
    if let Some(fragment) = fragment {
        let declared = percent_decode_str(fragment).decode_utf8_lossy();
        if !declared.is_empty() && declared != spec.name {
            tracing::warn!(
                target: "neko_import::zapret::codec",
                declared_name = %declared,
                payload_name = %spec.name,
                "zapret:// fragment disagrees with the payload name; the payload is authoritative"
            );
        }
    }
    Ok(spec)
}

fn strip_scheme(input: &str) -> Option<&str> {
    let head = input.as_bytes().get(..ZAPRET_SCHEME.len())?;
    if head.eq_ignore_ascii_case(ZAPRET_SCHEME.as_bytes()) {
        input.get(ZAPRET_SCHEME.len()..)
    } else {
        None
    }
}

fn inflate_bounded(compressed: &[u8]) -> Result<Vec<u8>, PublicError> {
    let mut out = Vec::new();
    let ceiling = u64::try_from(MAX_DECOMPRESSED_BYTES)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    DeflateDecoder::new(compressed)
        .take(ceiling)
        .read_to_end(&mut out)
        .map_err(|error| {
            PublicError::new(
                ErrorCode::ParseFailed,
                format!("zapret:// payload is not valid deflate data: {error}"),
            )
        })?;
    if out.len() > MAX_DECOMPRESSED_BYTES {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            format!("zapret:// payload inflates past the {MAX_DECOMPRESSED_BYTES} byte limit"),
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zapret::test_support::{asset, port, spec_fixture};
    use neko_domain::zapret::{
        FakePayload, FakePayloads, FilterSet, Fooling, IpIdMode, Proto, StrategyProvenance,
        Technique, WindowSpec, ZapretProfile,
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
}
