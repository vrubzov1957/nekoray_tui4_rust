use neko_domain::{ErrorCode, PublicError};

pub const MAX_NESTED_DEPTH: usize = 4;
pub const MAX_IMPORT_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_ENTRIES: usize = 200_000;
pub const MAX_LINE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct SourceLimits {
    pub max_bytes: usize,
    pub max_entries: usize,
    pub max_line_bytes: usize,
    pub max_depth: usize,
}

impl Default for SourceLimits {
    fn default() -> Self {
        Self {
            max_bytes: MAX_IMPORT_BYTES,
            max_entries: MAX_ENTRIES,
            max_line_bytes: MAX_LINE_BYTES,
            max_depth: MAX_NESTED_DEPTH,
        }
    }
}

pub fn validate_source(input: &str, limits: SourceLimits) -> Result<(), PublicError> {
    if input.len() > limits.max_bytes {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "import source exceeds 64 MiB limit",
        ));
    }
    // The per-line bound protects the URI parser from one absurd *entry*. A document whose
    // every line exceeds the bound is not a list of entries at all: it is one wrapped payload
    // (a base64 subscription blob, or a minified JSON/YAML document) that the pipeline decodes
    // as a whole document. Rejecting that shape made legitimate single-line subscriptions
    // impossible to import. A mixed document, where an overlong line sits next to ordinary
    // entry lines, is still treated as a malformed list and rejected.
    let mut entries = 0usize;
    let mut overlong = 0usize;
    for line in input.lines() {
        if line.trim().is_empty() {
            continue;
        }
        entries = entries.saturating_add(1);
        if line.len() > limits.max_line_bytes {
            overlong = overlong.saturating_add(1);
        }
    }
    if overlong > 0 && overlong != entries {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "import source contains an overlong line",
        ));
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct DecodedText {
    pub text: String,
    pub encoding: &'static str,
    pub sanitized_controls: usize,
}

/// Decode subscription/import bytes without treating common legacy text encodings or a sparse
/// damaged control byte as a binary payload. Dense controls/NULs still fail closed.
pub fn decode_text_bytes(bytes: &[u8], limits: SourceLimits) -> Result<DecodedText, PublicError> {
    if bytes.len() > limits.max_bytes {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "import source exceeds 64 MiB limit",
        ));
    }
    let (text, encoding) = if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        (
            String::from_utf8(rest.to_vec()).map_err(|error| {
                PublicError::new(
                    ErrorCode::ParseFailed,
                    "UTF-8 BOM source contains invalid UTF-8",
                )
                .detail(error.to_string())
            })?,
            "utf-8-bom",
        )
    } else if bytes.starts_with(&[0xFF, 0xFE]) {
        (decode_utf16(&bytes[2..], true)?, "utf-16le")
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        (decode_utf16(&bytes[2..], false)?, "utf-16be")
    // BOM-less UTF-16 containing only ASCII code points is also byte-valid UTF-8 because NUL
    // is legal in UTF-8. Detect the strong alternating-NUL signature before the UTF-8 fast path;
    // otherwise short field configs such as `ss://` are misclassified as binary later.
    } else if let Some(little_endian) = likely_utf16(bytes) {
        (
            decode_utf16(bytes, little_endian)?,
            if little_endian {
                "utf-16le-heuristic"
            } else {
                "utf-16be-heuristic"
            },
        )
    } else if let Ok(text) = std::str::from_utf8(bytes) {
        (text.to_owned(), "utf-8")
    } else {
        decode_legacy_text(bytes)?
    };

    let (text, sanitized_controls) = sanitize_or_reject_controls(text)?;
    validate_source(&text, limits)?;
    tracing::debug!(
        target: "neko_import::pipeline",
        stage = "decode",
        source_bytes = bytes.len(),
        decoded_bytes = text.len(),
        encoding,
        sanitized_controls,
        "import source decoded"
    );
    Ok(DecodedText {
        text,
        encoding,
        sanitized_controls,
    })
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> Result<String, PublicError> {
    if bytes.len() % 2 != 0 {
        return Err(PublicError::new(
            ErrorCode::ParseFailed,
            "UTF-16 import source has an odd byte length",
        ));
    }
    let units = bytes.chunks_exact(2).map(|pair| {
        if little_endian {
            u16::from_le_bytes([pair[0], pair[1]])
        } else {
            u16::from_be_bytes([pair[0], pair[1]])
        }
    });
    let mut out = String::with_capacity(bytes.len() / 2);
    for decoded in std::char::decode_utf16(units) {
        match decoded {
            Ok(ch) => out.push(ch),
            Err(_) => out.push('\u{FFFD}'),
        }
    }
    Ok(out)
}

fn likely_utf16(bytes: &[u8]) -> Option<bool> {
    if bytes.len() < 8 || bytes.len() % 2 != 0 {
        return None;
    }
    let sample = &bytes[..bytes.len().min(4096)];
    let pairs = sample.len() / 2;
    if pairs == 0 {
        return None;
    }
    let even_zero = sample.iter().step_by(2).filter(|&&b| b == 0).count();
    let odd_zero = sample
        .iter()
        .skip(1)
        .step_by(2)
        .filter(|&&b| b == 0)
        .count();
    // Compare ratios without integer division. The old `pairs / 10` floor became zero for
    // short valid UTF-16 samples (for example five code units), so `0 < 0` rejected the exact
    // BOM-less pattern the heuristic is meant to recognize. The sample is bounded to 4096 bytes,
    // therefore these products cannot overflow `usize`.
    if odd_zero.saturating_mul(3) > pairs && even_zero.saturating_mul(10) < pairs {
        Some(true)
    } else if even_zero.saturating_mul(3) > pairs && odd_zero.saturating_mul(10) < pairs {
        Some(false)
    } else {
        None
    }
}

fn decode_legacy_text(bytes: &[u8]) -> Result<(String, &'static str), PublicError> {
    if bytes.iter().filter(|&&byte| byte == 0).count() > bytes.len().saturating_div(200).max(2) {
        return Err(binary_source_error());
    }
    // Score a bounded prefix directly from bytes, then decode only the selected candidate. This
    // avoids materializing two full decoded copies near the 64 MiB import ceiling.
    let score_1251 = single_byte_score(bytes, &CP1251, true);
    let score_1252 = single_byte_score(bytes, &CP1252, false);
    let (table, encoding, score) = if score_1251 > score_1252.saturating_add(12) {
        (&CP1251, "windows-1251", score_1251)
    } else {
        (&CP1252, "windows-1252", score_1252)
    };
    if score < 0 {
        return Err(binary_source_error());
    }
    Ok((decode_single_byte(bytes, table), encoding))
}

fn decode_single_byte(bytes: &[u8], table: &[u32; 128]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &byte in bytes {
        if byte < 0x80 {
            out.push(char::from(byte));
        } else {
            out.push(char::from_u32(table[usize::from(byte - 0x80)]).unwrap_or('\u{FFFD}'));
        }
    }
    out
}

fn single_byte_score(bytes: &[u8], table: &[u32; 128], cyrillic_bonus: bool) -> i64 {
    let mut score = 0i64;
    for &byte in bytes.iter().take(16_384) {
        let ch = if byte < 0x80 {
            char::from(byte)
        } else {
            char::from_u32(table[usize::from(byte - 0x80)]).unwrap_or('\u{FFFD}')
        };
        if ch == '\n' || ch == '\r' || ch == '\t' || !ch.is_control() {
            score += 1;
        } else {
            score -= 20;
        }
        if cyrillic_bonus && ('\u{0400}'..='\u{04FF}').contains(&ch) {
            score += 3;
        }
        if ch == '\u{FFFD}' {
            score -= 8;
        }
    }
    score
}

fn sanitize_or_reject_controls(text: String) -> Result<(String, usize), PublicError> {
    let forbidden = text
        .chars()
        .filter(|&ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
        .count();
    if forbidden == 0 {
        return Ok((text, 0));
    }
    let chars = text.chars().count().max(1);
    let line_breaks = text.bytes().filter(|&byte| byte == b'\n').count();
    // The relative bound is the real guard: at most one damaged character per 200. The absolute
    // allowance must scale with the document, otherwise a multi-megabyte subscription with a
    // handful of damaged bytes is misread as a binary payload. A dense binary blob fails the
    // relative bound long before the allowance matters, so this stays fail-closed for real
    // binaries while a large proxy list with sparse damage imports normally.
    let allowance = chars.saturating_div(4096).max(32);
    let sparse_large_text = chars >= 1024
        && line_breaks > 0
        && forbidden <= allowance
        && forbidden.saturating_mul(200) <= chars;
    if !sparse_large_text {
        return Err(binary_source_error());
    }
    let sanitized = text
        .chars()
        .map(|ch| {
            if ch.is_control() && !matches!(ch, '\n' | '\r' | '\t') {
                '\u{FFFD}'
            } else {
                ch
            }
        })
        .collect();
    Ok((sanitized, forbidden))
}

fn binary_source_error() -> PublicError {
    PublicError::new(
        ErrorCode::ParseFailed,
        "import source looks binary or uses an unsupported text encoding",
    )
}

const CP1251: [u32; 128] = [
    0x0402, 0x0403, 0x201A, 0x0453, 0x201E, 0x2026, 0x2020, 0x2021, 0x20AC, 0x2030, 0x0409, 0x2039,
    0x040A, 0x040C, 0x040B, 0x040F, 0x0452, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014,
    0xFFFD, 0x2122, 0x0459, 0x203A, 0x045A, 0x045C, 0x045B, 0x045F, 0x00A0, 0x040E, 0x045E, 0x0408,
    0x00A4, 0x0490, 0x00A6, 0x00A7, 0x0401, 0x00A9, 0x0404, 0x00AB, 0x00AC, 0x00AD, 0x00AE, 0x0407,
    0x00B0, 0x00B1, 0x0406, 0x0456, 0x0491, 0x00B5, 0x00B6, 0x00B7, 0x0451, 0x2116, 0x0454, 0x00BB,
    0x0458, 0x0405, 0x0455, 0x0457, 0x0410, 0x0411, 0x0412, 0x0413, 0x0414, 0x0415, 0x0416, 0x0417,
    0x0418, 0x0419, 0x041A, 0x041B, 0x041C, 0x041D, 0x041E, 0x041F, 0x0420, 0x0421, 0x0422, 0x0423,
    0x0424, 0x0425, 0x0426, 0x0427, 0x0428, 0x0429, 0x042A, 0x042B, 0x042C, 0x042D, 0x042E, 0x042F,
    0x0430, 0x0431, 0x0432, 0x0433, 0x0434, 0x0435, 0x0436, 0x0437, 0x0438, 0x0439, 0x043A, 0x043B,
    0x043C, 0x043D, 0x043E, 0x043F, 0x0440, 0x0441, 0x0442, 0x0443, 0x0444, 0x0445, 0x0446, 0x0447,
    0x0448, 0x0449, 0x044A, 0x044B, 0x044C, 0x044D, 0x044E, 0x044F,
];

const CP1252: [u32; 128] = [
    0x20AC, 0xFFFD, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039,
    0x0152, 0xFFFD, 0x017D, 0xFFFD, 0xFFFD, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014,
    0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0xFFFD, 0x017E, 0x0178, 0x00A0, 0x00A1, 0x00A2, 0x00A3,
    0x00A4, 0x00A5, 0x00A6, 0x00A7, 0x00A8, 0x00A9, 0x00AA, 0x00AB, 0x00AC, 0x00AD, 0x00AE, 0x00AF,
    0x00B0, 0x00B1, 0x00B2, 0x00B3, 0x00B4, 0x00B5, 0x00B6, 0x00B7, 0x00B8, 0x00B9, 0x00BA, 0x00BB,
    0x00BC, 0x00BD, 0x00BE, 0x00BF, 0x00C0, 0x00C1, 0x00C2, 0x00C3, 0x00C4, 0x00C5, 0x00C6, 0x00C7,
    0x00C8, 0x00C9, 0x00CA, 0x00CB, 0x00CC, 0x00CD, 0x00CE, 0x00CF, 0x00D0, 0x00D1, 0x00D2, 0x00D3,
    0x00D4, 0x00D5, 0x00D6, 0x00D7, 0x00D8, 0x00D9, 0x00DA, 0x00DB, 0x00DC, 0x00DD, 0x00DE, 0x00DF,
    0x00E0, 0x00E1, 0x00E2, 0x00E3, 0x00E4, 0x00E5, 0x00E6, 0x00E7, 0x00E8, 0x00E9, 0x00EA, 0x00EB,
    0x00EC, 0x00ED, 0x00EE, 0x00EF, 0x00F0, 0x00F1, 0x00F2, 0x00F3, 0x00F4, 0x00F5, 0x00F6, 0x00F7,
    0x00F8, 0x00F9, 0x00FA, 0x00FB, 0x00FC, 0x00FD, 0x00FE, 0x00FF,
];

#[cfg(test)]
mod decode_tests {
    use super::*;

    #[test]
    fn decodes_utf16le_bom() {
        let bytes = [0xFF, 0xFE, b's', 0, b's', 0, b':', 0, b'/', 0, b'/', 0];
        let decoded = decode_text_bytes(&bytes, SourceLimits::default()).unwrap();
        assert_eq!(decoded.text, "ss://");
        assert_eq!(decoded.encoding, "utf-16le");
    }

    #[test]
    fn decodes_utf16be_without_bom_by_nul_pattern() {
        let bytes = [0, b's', 0, b's', 0, b':', 0, b'/', 0, b'/'];
        let decoded = decode_text_bytes(&bytes, SourceLimits::default()).unwrap();
        assert_eq!(decoded.text, "ss://");
        assert_eq!(decoded.encoding, "utf-16be-heuristic");
    }

    #[test]
    fn decodes_short_utf16le_without_bom_by_nul_pattern() {
        let bytes = [b's', 0, b's', 0, b':', 0, b'/', 0, b'/', 0];
        let decoded = decode_text_bytes(&bytes, SourceLimits::default()).unwrap();
        assert_eq!(decoded.text, "ss://");
        assert_eq!(decoded.encoding, "utf-16le-heuristic");
    }

    #[test]
    fn decodes_windows_1251_cyrillic() {
        let raw = [
            0xCC, 0xEE, 0xF1, 0xEA, 0xE2, 0xE0, b'\n', b's', b's', b':', b'/', b'/',
        ];
        let decoded = decode_text_bytes(&raw, SourceLimits::default()).unwrap();
        assert!(decoded.text.starts_with("Москва"));
        assert_eq!(decoded.encoding, "windows-1251");
    }

    #[test]
    fn sanitizes_sparse_control_in_large_text() {
        let mut raw = vec![b'a'; 2048];
        raw[100] = b'\n';
        raw[1200] = 0x01;
        let decoded = decode_text_bytes(&raw, SourceLimits::default()).unwrap();
        assert_eq!(decoded.sanitized_controls, 1);
        assert!(decoded.text.contains('\u{FFFD}'));
    }

    #[test]
    fn rejects_dense_binary_controls() {
        let raw = vec![0x01; 2048];
        assert!(decode_text_bytes(&raw, SourceLimits::default()).is_err());
    }
}
