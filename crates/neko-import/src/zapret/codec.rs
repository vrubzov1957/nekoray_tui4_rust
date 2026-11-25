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
mod tests;
