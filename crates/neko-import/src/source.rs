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
    /// Number of latin-1 mojibake runs restored to their original characters.
    pub repaired_mojibake: usize,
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

    // A provider that serves UTF-8 through a single-byte decoder bakes the damage into the file:
    // every byte of a multi-byte sequence survives as a `U+00xx` character. Restore those runs
    // before the control census, otherwise the C1 characters they contain are read as binary
    // damage and the whole source is refused.
    let (text, repaired_mojibake) = match repair_latin1_mojibake(&text) {
        Some(repaired) => repaired,
        None => (text, 0),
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
        repaired_mojibake,
        "import source decoded"
    );
    Ok(DecodedText {
        text,
        encoding,
        sanitized_controls,
        repaired_mojibake,
    })
}

/// Reverse a latin-1 (ISO-8859-1) mis-decode of multi-byte UTF-8 text.
///
/// A provider that pipes UTF-8 bytes through a single-byte decoder turns each byte of a multi-byte
/// sequence into the character with the same code point. A four-byte emoji such as `U+1F1F7`
/// therefore arrives as the four characters `U+00F0`, `U+009F`, `U+0087`, `U+00B7`. The damage is
/// exactly invertible: mapping the run back to bytes and re-running the UTF-8 decoder reproduces
/// the original text.
///
/// The repair is deliberately narrow, in the spirit of ADR-0022 decision 5. It fires only on a
/// maximal run of `U+0080..=U+00FF` characters that *contains at least one C1 control*
/// (`U+0080..=U+009F`), because a C1 control cannot occur in legitimate text — its presence is
/// proof that a single-byte decoder ran over UTF-8. A run that does not re-validate as UTF-8 is
/// left untouched, so unrecoverable damage still falls through to the sanitizer rather than being
/// guessed at. Runs that decode to a control character are rejected too, so the repair can never
/// re-introduce the very bytes the sanitizer exists to remove.
///
/// Returns `None` when nothing was repaired, so the common clean path allocates nothing.
fn repair_latin1_mojibake(text: &str) -> Option<(String, usize)> {
    let mut out = String::with_capacity(text.len());
    let mut run = String::new();
    let mut repaired_runs = 0usize;
    for ch in text.chars() {
        if matches!(ch, '\u{80}'..='\u{FF}') {
            run.push(ch);
            continue;
        }
        if flush_mojibake_run(&mut run, &mut out) {
            repaired_runs = repaired_runs.saturating_add(1);
        }
        out.push(ch);
    }
    if flush_mojibake_run(&mut run, &mut out) {
        repaired_runs = repaired_runs.saturating_add(1);
    }
    if repaired_runs == 0 {
        return None;
    }
    Some((out, repaired_runs))
}

/// Append one maximal `U+0080..=U+00FF` run to `out`, restored when the run is provably mojibake.
/// Returns `true` when the run was restored instead of copied.
fn flush_mojibake_run(run: &mut String, out: &mut String) -> bool {
    if run.is_empty() {
        return false;
    }
    let restored = restore_latin1_run(run);
    if let Some(restored) = &restored {
        out.push_str(restored);
    } else {
        out.push_str(run);
    }
    run.clear();
    restored.is_some()
}

/// Decode one latin-1 mojibake run back to text, or `None` when the run is not provably mojibake.
fn restore_latin1_run(run: &str) -> Option<String> {
    if !run.chars().any(is_c1_control) {
        return None;
    }
    let mut bytes = Vec::with_capacity(run.len());
    for ch in run.chars() {
        bytes.push(u8::try_from(u32::from(ch)).ok()?);
    }
    let restored = std::str::from_utf8(&bytes).ok()?;
    // The restored text must itself be free of forbidden controls. Without this the repair could
    // hand the sanitizer a fresh control byte that the run's own C1 character was standing in for.
    if restored
        .chars()
        .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
    {
        return None;
    }
    Some(restored.to_owned())
}

const fn is_c1_control(ch: char) -> bool {
    matches!(ch, '\u{80}'..='\u{9F}')
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> Result<String, PublicError> {
    if !bytes.len().is_multiple_of(2) {
        return Err(PublicError::new(
            ErrorCode::ParseFailed,
            "UTF-16 import source has an odd byte length",
        ));
    }
    let units = bytes.as_chunks::<2>().0.iter().map(|pair| {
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
    if bytes.len() < 8 || !bytes.len().is_multiple_of(2) {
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
    // A manual count rather than `filter(..).count()`: the only crate that answers this in one call
    // is `bytecount`, and one loop over a prefix the caller already bounded is not a dependency.
    let mut zeros = 0usize;
    for &byte in bytes {
        zeros += usize::from(byte == 0);
    }
    if zeros > bytes.len().saturating_div(200).max(2) {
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
    // The relative bound is the only sound guard: damaged characters must stay a negligible
    // fraction of the document, at most one per 200. An absolute cap cannot express that. A
    // provider that bakes a single-byte decode of UTF-8 into its output produces thousands of
    // damaged characters in a large list while still leaving the text 99.8% intact — a real
    // 1.32 M character subscription carried 2,366 of them, and the old `chars / 4096` cap
    // (322 here) rejected the whole file even though the relative bound passes it with a factor
    // of 2.8 to spare. Dense binary fails the relative bound long before any cap could matter:
    // a payload of repeated `0x01` is 100% controls, not 0.5%.
    let sparse_text = chars >= 1024 && line_breaks > 0 && forbidden.saturating_mul(200) <= chars;
    if !sparse_text {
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

    /// The four bytes of `U+1F1F7` seen through a latin-1 decoder.
    const MOJIBAKE_RU: &str = "\u{F0}\u{9F}\u{87}\u{B7}\u{F0}\u{9F}\u{87}\u{BA}";

    #[test]
    fn restores_latin1_mojibake_of_multi_byte_utf8() {
        let raw = format!(
            "vless://00000000-0000-0000-0000-000000000001@example.com:443#{MOJIBAKE_RU} node\n"
        );
        let decoded = decode_text_bytes(raw.as_bytes(), SourceLimits::default()).unwrap();
        assert_eq!(decoded.repaired_mojibake, 1);
        assert_eq!(decoded.sanitized_controls, 0);
        assert!(decoded.text.contains("\u{1F1F7}\u{1F1FA} node"));
    }

    #[test]
    fn a_latin1_run_without_a_c1_control_is_left_alone() {
        // `é©` is a legal pair of latin-1 characters and its bytes happen to spell `U+0269`.
        // Without a C1 control in the run there is no proof of mojibake, so nothing is restored.
        let raw = "vless://00000000-0000-0000-0000-000000000001@example.com:443#Caf\u{E9}\u{A9}\n";
        let decoded = decode_text_bytes(raw.as_bytes(), SourceLimits::default()).unwrap();
        assert_eq!(decoded.repaired_mojibake, 0);
        assert!(decoded.text.contains("Caf\u{E9}\u{A9}"));
    }

    #[test]
    fn an_unrecoverable_c1_run_is_sanitized_not_guessed() {
        // A lone C1 control has no bytes that re-validate as UTF-8, so the repair must decline and
        // the sanitizer must still see it.
        let mut raw = String::from(
            "vless://00000000-0000-0000-0000-000000000001@example.com:443#name\u{9F}\n",
        );
        raw.push_str(&"a".repeat(2048));
        raw.push('\n');
        let decoded = decode_text_bytes(raw.as_bytes(), SourceLimits::default()).unwrap();
        assert_eq!(decoded.repaired_mojibake, 0);
        assert_eq!(decoded.sanitized_controls, 1);
        assert!(decoded.text.contains('\u{FFFD}'));
    }

    #[test]
    fn proportional_c1_damage_in_a_large_document_is_not_binary() {
        // The regression this guards: 2,366 C1 characters in 1.32 M characters (one per 558) were
        // refused because the old absolute cap allowed only `chars / 4096`. The relative bound is
        // the real test and it passes with room to spare.
        let mut raw = String::new();
        for index in 0..200 {
            if index % 5 == 0 {
                raw.push_str(
                    "vless://00000000-0000-0000-0000-000000000001@example.com:443#tag\u{9F}\n",
                );
            } else {
                raw.push_str(
                    "vless://00000000-0000-0000-0000-000000000002@example.net:8443#plain-name-here\n",
                );
            }
        }
        assert!(raw.chars().count() > 12_000);
        let decoded = decode_text_bytes(raw.as_bytes(), SourceLimits::default()).unwrap();
        assert_eq!(decoded.sanitized_controls, 40);
    }

    #[test]
    fn dense_c1_controls_are_still_rejected_after_the_repair() {
        let mut raw = String::new();
        for _ in 0..2048 {
            raw.push('\u{9F}');
        }
        assert!(decode_text_bytes(raw.as_bytes(), SourceLimits::default()).is_err());
    }
}
