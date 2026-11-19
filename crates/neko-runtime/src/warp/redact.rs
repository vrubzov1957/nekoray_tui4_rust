//! The one place a WARP secret is allowed to be removed from text (handbook §15.2, `ADR-0078`
//! decision 6).
//!
//! # Why this is a function and not a habit
//!
//! Four places in this subsystem can carry a token into a log line, an error `detail`, or a
//! `PublicError` that ends up on a screen and in a support conversation: the two API responses, the
//! sidecar's own output, and a JSON body we failed to parse and are obliged to quote. "Remember to
//! redact the one you thought of" is not a control. One function with four fixtures is, and the
//! fixtures are the reason this file has tests at all.
//!
//! # Why it rewrites the text rather than a parsed structure
//!
//! An earlier shape of this function parsed JSON and re-serialised it. That is precise about *which*
//! values are secrets and it was wrong for the job: `serde_json` sorts object keys, so every diagnostic
//! of a JSON body came back **reordered**, which is useless in a bug report where the order is what the
//! reader is looking at. Re-serialising a secret out of evidence destroys the evidence.
//!
//! So this is a scanner over the original characters: it copies everything, replaces the spans that
//! hold a secret, and leaves the rest — including key order, whitespace and line breaks — exactly as it
//! found them.
//!
//! # What it removes
//!
//! * The **value** of a quoted `"private_key"`, `"access_token"` or `"license"` field, at any depth,
//!   in JSON or in a header line.
//! * The token of any `bearer …` — the header Cloudflare's API expects and the one a proxy log prints.
//! * Any base64-shaped run of 40 characters or more. That length is not a guess: the secrets here are a
//!   138-byte SEC1 key and a 32-byte token, so 40 is far below the shortest thing that really is one
//!   and far above a device id, an address, an SNI or a sentence.
//!
//! # What it deliberately leaves
//!
//! * **Hex runs.** A 64-character SHA-256 digest is in base64's alphabet and would otherwise be eaten,
//!   and a digest is exactly what a reader compares against a recomputed one. A run of nothing but hex
//!   digits is not treated as a secret; the odds of a real token being all-hex across 40 characters are
//!   negligible, and the cost of being wrong here is a broken diagnostic rather than a leak.
//! * **Prose.** A short word is never touched, whatever it is. A redactor that blanks anything long
//!   enough makes this subsystem's diagnostics unreadable, and unreadable diagnostics are how a
//!   registration failure gets debugged by guessing.

/// The text a removed secret is replaced with.
///
/// `<redacted>` rather than `***` so that it is the same word [`SecretString`](neko_domain::SecretString)
/// and [`MasqueAccount`](neko_domain::MasqueAccount) print, and a reader comparing a log line with
/// a debug dump sees one token, not two.
const REDACTED: &str = "<redacted>";

/// The quoted JSON (or header) names whose **values** are secrets wherever they appear.
///
/// `license` is in the list although the account has no such field: handbook §3.3 keeps WARP+ keys out
/// of the product, and a response that mentions one must not be quoted verbatim into an error simply
/// because this crate has nowhere to put it.
///
/// `password` and `pass` are here for chain mode (`CD-21`, chain handbook §9). The chain session
/// password is a 32-byte secret that is written into a sing-box inbound (`users[].password`) and an
/// Xray outbound (`servers[].users[].pass`) — two names, one secret. Its length would usually save
/// it, since the run-length rule below catches anything base64-shaped over forty characters, but
/// "usually" is not a control: a diagnostic is exactly where a short test fixture or a truncated
/// value would end up, and a config dump is the most likely thing to be quoted into one.
const SECRET_KEYS: &[&str] = &["private_key", "access_token", "license", "password", "pass"];

/// The shortest run treated as a secret. See the module docs.
const MIN_SECRET_RUN: usize = 40;

/// Remove every secret `text` carries, and return what is safe to log or to show.
///
/// # Panics
///
/// Never. This runs on error paths, and a panic in a redactor turns a leak into a crash.
#[must_use]
pub fn redact(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'"' {
            let Some((content_start, content_end, next)) = quoted_span(bytes, index) else {
                // A quote with no partner is not a string; copy the byte and carry on rather than
                // treating the rest of the line as one enormous field.
                out.push('"');
                index += 1;
                continue;
            };
            let inner = &text[content_start..content_end];
            if SECRET_KEYS.contains(&inner) {
                // The name is kept, because a diagnostic that says `private_key: <redacted>` tells the
                // reader which field was there and one that says `<redacted>` tells them nothing.
                out.push_str(&text[index..next]);
                index = redact_secret_field_value(bytes, next, &mut out, text);
                continue;
            }
            out.push('"');
            match bearer_scheme(inner) {
                Some(scheme) => {
                    out.push_str(scheme);
                    out.push_str(REDACTED);
                }
                // Every other string still goes through the length rule: a secret arrives inside a
                // field nobody named, and this is the only place that catches it.
                None => out.push_str(&redact_runs(inner)),
            }
            out.push('"');
            index = next;
            continue;
        }
        if is_run_start(bytes[index]) {
            let end = (index..bytes.len())
                .find(|position| !is_run_byte(bytes[*position]))
                .unwrap_or(bytes.len());
            out.push_str(&redact_runs(&text[index..end]));
            index = end;
            continue;
        }
        let width = utf8_width(bytes[index]);
        out.push_str(&text[index..index + width]);
        index += width;
    }
    out
}

/// Copy the separator up to the value of a secret field and blank the value.
///
/// Returns the index just past the blanked value. A field whose value is not a quoted string — a
/// number, an object, nothing at all — is left alone: there is nothing to blank, and a document that
/// stops matching its own schema is a worse problem than the one being redacted.
fn redact_secret_field_value(
    bytes: &[u8],
    after_name: usize,
    out: &mut String,
    text: &str,
) -> usize {
    let mut cursor = after_name;
    while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
        cursor += 1;
    }
    if cursor >= bytes.len() || bytes[cursor] != b':' {
        return after_name;
    }
    cursor += 1;
    while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
        cursor += 1;
    }
    if cursor >= bytes.len() || bytes[cursor] != b'"' {
        return after_name;
    }
    let Some((_, _, after_value)) = quoted_span(bytes, cursor) else {
        return after_name;
    };
    out.push_str(&text[after_name..cursor]);
    out.push('"');
    out.push_str(REDACTED);
    out.push('"');
    after_value
}

/// The `bearer ` prefix of a credential string, if it is one.
///
/// The length rule alone catches every token this subsystem holds, because they are all longer than
/// 40 characters. This rule is for the one that would slip through — a short token in a header dump —
/// and it is scoped to the value of a credential-shaped string so that a line of prose containing the
/// word is not rewritten.
fn bearer_scheme(value: &str) -> Option<&str> {
    const SCHEME: &str = "bearer ";
    if value.len() <= SCHEME.len() || !value[..SCHEME.len()].eq_ignore_ascii_case(SCHEME) {
        return None;
    }
    Some(&value[..SCHEME.len()])
}

/// Blank every secret-shaped run inside `text`, leaving everything else in place.
fn redact_runs(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < bytes.len() {
        if is_run_start(bytes[index]) {
            let end = (index..bytes.len())
                .find(|position| !is_run_byte(bytes[*position]))
                .unwrap_or(bytes.len());
            let run = &text[index..end];
            if looks_like_secret(run) {
                out.push_str(REDACTED);
            } else {
                out.push_str(run);
            }
            index = end;
            continue;
        }
        let width = utf8_width(bytes[index]);
        out.push_str(&text[index..index + width]);
        index += width;
    }
    out
}

/// The quoted string starting at `start`: `(content_start, content_end, next_index)`.
///
/// `None` when the text has no closing quote.
fn quoted_span(bytes: &[u8], start: usize) -> Option<(usize, usize, usize)> {
    let mut index = start + 1;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            b'"' => return Some((start + 1, index, index + 1)),
            _ => index += 1,
        }
    }
    None
}

/// Whether `text` is a base64 blob long enough to be a secret and not a digest.
fn looks_like_secret(text: &str) -> bool {
    text.len() >= MIN_SECRET_RUN
        && !text.bytes().all(|byte| byte.is_ascii_hexdigit())
        && text.bytes().all(is_run_byte)
}

fn is_run_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=' | b'-' | b'_')
}

fn is_run_start(byte: u8) -> bool {
    is_run_byte(byte)
}

fn utf8_width(byte: u8) -> usize {
    if byte < 0x80 {
        1
    } else if byte >= 0xF0 {
        4
    } else if byte >= 0xE0 {
        3
    } else if byte >= 0xC0 {
        2
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A base64 blob of the length a real token has, so a fixture cannot pass by being too short.
    ///
    /// The characters are all letters and all distinct per `marker`, and they stay inside `[A-Z]` on
    /// purpose: a fixture that accidentally produced a bracket or an equals sign would be split into
    /// shorter runs by the scanner and would then pass for a reason that has nothing to do with
    /// redaction.
    fn token(marker: u8) -> String {
        let mut out = String::new();
        for index in 0..64u8 {
            out.push(char::from(b'A' + ((index + marker) % 26)));
        }
        out
    }

    #[test]
    fn a_json_body_loses_both_named_secrets_and_keeps_everything_else_in_place() {
        let body = format!(
            r#"{{"id":"device-abc","access_token":"{}","config":{{"interface":{{"addresses":{{"v4":"172.16.0.2"}}}}}},"error":null}}"#,
            token(1)
        );
        let redacted = redact(&body);
        assert!(!redacted.contains(&token(1)), "the device token survived");
        assert!(redacted.contains("device-abc"), "an id is not a secret");
        assert!(
            redacted.contains("172.16.0.2"),
            "an address is not a secret"
        );
        // The key names and the order survive; only the values do. A reader of the diagnostic needs to
        // know *which* field was present and in what order the body arrived.
        assert!(redacted.contains("\"access_token\":\"<redacted>\""));
        assert_eq!(
            redacted.replace("<redacted>", "X"),
            body.replace(&token(1), "X"),
            "nothing but the secret value may differ"
        );
    }

    #[test]
    fn a_named_secret_is_blanked_at_any_depth_and_whitespace_is_kept() {
        // The real risk is a secret nested inside `config`, and the real text is an engine's own
        // pretty-printed output rather than something this crate produced.
        let body = format!(
            "{{\n  \"account\": {{\n    \"private_key\": \"{}\",\n    \"license\": \"warp-plus-key\",\n    \"id\": \"abc\"\n  }}\n}}",
            token(2)
        );
        let redacted = redact(&body);
        assert!(!redacted.contains(&token(2)));
        assert!(!redacted.contains("warp-plus-key"));
        assert!(redacted.contains("\"private_key\": \"<redacted>\""));
        // The line breaks and indentation are the reason this is a scanner and not a re-serialiser.
        assert!(redacted.contains("\n  \"account\": {\n"));
    }

    #[test]
    fn a_bearer_credential_is_blanked_whether_or_not_it_is_long() {
        // The long one is caught by the length rule alone; the short one needs the explicit rule, and
        // it is the case that would otherwise be quoted verbatim into a proxy log.
        for line in [
            "sending PATCH with Authorization: Bearer abcdefghijklmnopqrstuvwxyz0123456789ABCD",
            r#"header dump: {"Authorization":"Bearer short-token"}"#,
        ] {
            let redacted = redact(line);
            assert!(
                !redacted.contains("abcdefghijklmnopqrstuvwxyz0123456789ABCD"),
                "{line}"
            );
            assert!(!redacted.contains("short-token"), "{line}");
            assert!(redacted.contains(REDACTED), "{line}");
            // The scheme is kept, so the reader knows a credential was here and not simply omitted.
            assert!(redacted.to_ascii_lowercase().contains("bearer"), "{line}");
        }
        // And prose that merely contains the word is not rewritten.
        let prose = "the bearer of this token is the device";
        assert_eq!(redact(prose), prose);
    }

    #[test]
    fn a_long_base64_run_is_blanked_even_without_a_key_name() {
        // The body quoted after a parse failure may have no key name at all, and a PEM-ish blob the
        // engine prints at startup is exactly that case.
        let line = format!("engine: loaded key {} for endpoint", token(3));
        let redacted = redact(&line);
        assert!(!redacted.contains(&token(3)));
        assert!(redacted.starts_with("engine: loaded key "));
        assert!(redacted.ends_with(" for endpoint"));
    }

    #[test]
    fn a_digest_is_not_mistaken_for_a_token() {
        // A SHA-256 is 64 hex characters, inside base64's alphabet, and it is the one value a reader
        // of a WARP diagnostic will want to compare. Eating it would make the log useless for exactly
        // the case it exists for.
        let digest = "a".repeat(64);
        let line = format!("endpoint digest {digest} recorded");
        assert_eq!(redact(&line), line);
        // And a 64-character run with any non-hex character in it is not a digest.
        let mixed = format!("{}x", "a".repeat(63));
        let line = format!("key {mixed} recorded");
        assert!(!redact(&line).contains(&mixed));
    }

    #[test]
    fn short_and_prose_text_is_left_byte_for_byte_as_it_was() {
        for line in [
            "invalid packet range value : d1",
            "connect: connection refused",
            "api.devices.cloudflare.com: connect: i/o timeout after 5001ms",
            "the request to https://api.cloudflareclient.com/v0a4471/reg returned 400",
            "",
            r#"{"success":false,"errors":[{"code":1001,"message":"Invalid public key"}]}"#,
            "00000000-0000-4000-8000-000000000001",
            "v4.2.1 6aa03fc97d12848dce34eedbd187fb1077b5d1ea",
        ] {
            assert_eq!(redact(line), line, "an ordinary diagnostic was rewritten");
        }
    }

    #[test]
    fn non_ascii_text_survives_a_redaction_pass() {
        // A byte-indexed scanner that walks UTF-8 as bytes will panic or corrupt the first multi-byte
        // character it meets. Both failure modes are covered here.
        let line = format!("проверка регистрации {} — ключ принят", token(4));
        let redacted = redact(&line);
        assert!(redacted.starts_with("проверка регистрации "));
        assert!(redacted.ends_with(" — ключ принят"));
        assert!(!redacted.contains(&token(4)));
        // A multi-byte character immediately followed by a secret, so the scanner has to resume at the
        // right byte offset rather than at the next character boundary.
        let adjacent = format!("ошибка:{}", token(5));
        let redacted = redact(&adjacent);
        assert!(redacted.starts_with("ошибка:"));
        assert!(!redacted.contains(&token(5)));
    }

    #[test]
    fn malformed_json_is_scanned_rather_than_trusted() {
        // A truncated body still gets its key blanked. Refusing to redact because the text does not
        // parse would make "the answer was not JSON" the most leaky error in the subsystem.
        let truncated = format!(r#"{{"id":"abc","private_key":"{}", "config":"#, token(6));
        let redacted = redact(&truncated);
        assert!(!redacted.contains(&token(6)));
        // And a stray quote with no partner does not hang or panic.
        assert_eq!(redact("a \" stray quote"), "a \" stray quote");
    }

    #[test]
    fn the_redactor_is_idempotent() {
        // Diagnostics are redacted once at the boundary and again by whoever copies them, and a second
        // pass must not eat the marker or the prose around it.
        for source in [
            format!(r#"{{"access_token":"{}","id":"x"}}"#, token(7)),
            format!("Authorization: Bearer {}", token(8)),
            format!("bare {} blob", token(9)),
        ] {
            let once = redact(&source);
            assert_eq!(redact(&once), once, "a second pass changed the text");
        }
    }

    /// Chain mode writes one session password into two configs under two different names —
    /// `users[].password` for a sing-box inbound, `users[].pass` for an Xray outbound — so both names
    /// are secrets (`CD-21`, chain handbook §9).
    ///
    /// The fixtures use a **short** value on purpose. A real session key is 44 base64 characters and
    /// the run-length rule above would blank it whether or not the key list knew its name; a test
    /// written with one would pass while the list this test exists for was never consulted.
    #[test]
    fn the_chain_session_password_is_blanked_under_both_of_its_names() {
        let inbound = r#"{"type":"socks","tag":"chain-in","listen":"127.0.0.1","listen_port":20417,"users":[{"username":"chain","password":"s3cret"}]}"#;
        let redacted = redact(inbound);
        assert!(
            !redacted.contains("s3cret"),
            "the sing-box name leaked: {redacted}"
        );
        assert!(redacted.contains("\"password\":\"<redacted>\""));

        let hop = r#"{"tag":"chain-hop","protocol":"socks","settings":{"servers":[{"address":"127.0.0.1","port":20417,"users":[{"user":"chain","pass":"s3cret"}]}]}}"#;
        let redacted = redact(hop);
        assert!(
            !redacted.contains("s3cret"),
            "the Xray name leaked: {redacted}"
        );
        assert!(redacted.contains("\"pass\":\"<redacted>\""));
        // The user name is not a secret and survives, so the diagnostic still says which entry the
        // password belonged to.
        assert!(redacted.contains("\"user\":\"chain\""));
    }
}
