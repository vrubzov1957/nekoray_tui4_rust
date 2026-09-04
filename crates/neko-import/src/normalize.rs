use sanitizer::normalize_without_controls;

// Kept local rather than adding a Unicode normalization dependency. We strip terminal controls
// and bidi controls, collapse whitespace, and preserve user-visible Unicode codepoints.
pub fn terminal_safe_single_line(input: &str) -> String {
    normalize_without_controls(input)
}

mod sanitizer {
    pub(super) fn normalize_without_controls(input: &str) -> String {
        let mut out = String::with_capacity(input.len());
        let mut pending_space = false;
        for ch in input.chars() {
            let bidi = matches!(ch as u32, 0x200e..=0x200f | 0x202a..=0x202e | 0x2066..=0x2069);
            if ch.is_control() || bidi || ch == '\u{009b}' || ch == '\u{001b}' {
                pending_space = true;
                continue;
            }
            if ch.is_whitespace() {
                pending_space = !out.is_empty();
                continue;
            }
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            out.push(ch);
        }
        out.trim().to_owned()
    }
}
