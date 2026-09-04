use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD},
};

pub(crate) fn decode_base64_text(input: &str) -> Option<String> {
    let compact: String = input.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    for engine in [&STANDARD, &URL_SAFE, &URL_SAFE_NO_PAD] {
        if let Ok(bytes) = engine.decode(compact.as_bytes()) {
            if let Ok(text) = String::from_utf8(bytes) {
                return Some(text);
            }
        }
    }
    let mut padded = compact;
    while !padded.len().is_multiple_of(4) {
        padded.push('=');
    }
    STANDARD
        .decode(padded.as_bytes())
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
}

pub(crate) fn decode_wrapped_scheme(input: &str) -> Option<String> {
    let (_, payload) = input.split_once("://")?;
    decode_base64_text(payload.trim())
}
