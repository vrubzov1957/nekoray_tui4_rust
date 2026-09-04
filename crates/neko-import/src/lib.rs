#![forbid(unsafe_code)]

pub mod canonical;
pub mod container;
pub mod detector;
pub mod export;
pub mod normalize;
pub mod protocols;
pub mod source;

use crate::{
    detector::detect_format,
    protocols::parse_uri,
    source::{SourceLimits, validate_source},
};
use base64::{Engine as _, engine::general_purpose};
use neko_domain::{
    ErrorCode, ImportFormat, ImportPreview, ImportWarning, InvalidImportEntry, PublicError,
    ServerDraft, SourceMeta,
};
use serde_json::Value;
use std::collections::HashSet;

pub fn preview_text(
    input: &str,
    source: SourceMeta,
    limits: SourceLimits,
) -> Result<ImportPreview, PublicError> {
    validate_source(input, limits)?;
    let detected = detect_format(input);
    let mut state = ParseState::new(detected, limits);
    parse_container(input, source, 0, &mut state)?;
    let found = state.servers.len() + state.invalid.len() + state.duplicates;
    Ok(ImportPreview {
        token: String::new(),
        detected_format: detected,
        servers: state.servers,
        warnings: state.warnings,
        invalid: state.invalid,
        duplicates_in_input: state.duplicates,
        found,
    })
}

struct ParseState {
    detected: ImportFormat,
    limits: SourceLimits,
    servers: Vec<ServerDraft>,
    warnings: Vec<ImportWarning>,
    invalid: Vec<InvalidImportEntry>,
    seen: HashSet<String>,
    duplicates: usize,
    entries_seen: usize,
}

impl ParseState {
    fn new(detected: ImportFormat, limits: SourceLimits) -> Self {
        Self {
            detected,
            limits,
            servers: Vec::new(),
            warnings: Vec::new(),
            invalid: Vec::new(),
            seen: HashSet::new(),
            duplicates: 0,
            entries_seen: 0,
        }
    }
    fn push(&mut self, draft: ServerDraft) {
        if self.seen.insert(draft.dedupe_key.clone()) {
            self.servers.push(draft);
        } else {
            self.duplicates += 1;
        }
    }
    fn bad(&mut self, message: String) {
        let index = self.entries_seen;
        self.invalid.push(InvalidImportEntry {
            index,
            reason_code: "parse_failed".into(),
            message,
        });
    }
}

fn parse_container(
    input: &str,
    mut source: SourceMeta,
    depth: usize,
    state: &mut ParseState,
) -> Result<(), PublicError> {
    if depth > state.limits.max_depth {
        return Err(PublicError::new(
            ErrorCode::ParseFailed,
            "nested import container depth exceeds limit",
        ));
    }
    source.original_format = state.detected;
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(());
    }

    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        if parse_json_value(&value, &source, state) {
            return Ok(());
        }
    }
    if looks_like_yaml(trimmed) {
        if let Ok(value) = yaml_serde::from_str::<Value>(trimmed) {
            if parse_yaml_value(&value, &source, state) {
                return Ok(());
            }
        }
    }
    if let Some(inner) = decode_wrapped(trimmed) {
        return parse_container(&inner, source, depth + 1, state);
    }

    let candidates = split_candidates(trimmed);
    if candidates.len() == 1 && !has_known_scheme(candidates[0]) {
        if let Some(decoded) = decode_probable_base64(candidates[0]) {
            return parse_container(&decoded, source, depth + 1, state);
        }
    }
    for line in candidates {
        if state.entries_seen >= state.limits.max_entries {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                "import entry count exceeds limit",
            ));
        }
        if line.len() > state.limits.max_line_bytes {
            state.bad("entry exceeds 64 KiB limit".into());
            continue;
        }
        state.entries_seen += 1;
        if !has_known_scheme(line) {
            if let Some(decoded) = decode_probable_base64(line) {
                parse_container(&decoded, source.clone(), depth + 1, state)?;
                continue;
            }
            state.bad("entry has no supported proxy URI scheme".into());
            continue;
        }
        match parse_uri(line, source.clone()) {
            Ok(draft) => state.push(draft),
            Err(err) => state.bad(err),
        }
    }
    Ok(())
}

fn parse_json_value(value: &Value, source: &SourceMeta, state: &mut ParseState) -> bool {
    if let Some(items) = value.get("outbounds").and_then(Value::as_array) {
        for item in items {
            parse_singbox_outbound(item, source, state);
        }
        return true;
    }
    if let Some(items) = value.get("servers").and_then(Value::as_array) {
        for item in items {
            if let Some(uri) = item.as_str() {
                state.entries_seen += 1;
                match parse_uri(uri, source.clone()) {
                    Ok(v) => state.push(v),
                    Err(e) => state.bad(e),
                }
            } else if let Ok(spec) = serde_json::from_value::<ServerDraft>(item.clone()) {
                state.entries_seen += 1;
                state.push(spec);
            }
        }
        return true;
    }
    if let Some(items) = value.get("outbounds").and_then(Value::as_object) {
        for item in items.values() {
            parse_singbox_outbound(item, source, state);
        }
        return true;
    }
    false
}

fn parse_singbox_outbound(item: &Value, source: &SourceMeta, state: &mut ParseState) {
    let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
    let server = item.get("server").and_then(Value::as_str).unwrap_or("");
    let port = item.get("server_port").and_then(Value::as_u64).unwrap_or(0);
    let tag = item.get("tag").and_then(Value::as_str).unwrap_or("noname");
    let uri = match kind {
        "vless" => item
            .get("uuid")
            .and_then(Value::as_str)
            .map(|id| format!("vless://{id}@{server}:{port}#{tag}")),
        "trojan" => item
            .get("password")
            .and_then(Value::as_str)
            .map(|p| format!("trojan://{p}@{server}:{port}#{tag}")),
        "hysteria2" => item
            .get("password")
            .or_else(|| item.get("auth"))
            .and_then(Value::as_str)
            .map(|p| format!("hy2://{p}@{server}:{port}#{tag}")),
        "socks" => Some(format!("socks5://{server}:{port}#{tag}")),
        _ => None,
    };
    state.entries_seen += 1;
    match uri {
        Some(uri) => match parse_uri(&uri, source.clone()) {
            Ok(v) => state.push(v),
            Err(e) => state.bad(e),
        },
        None => state.bad(format!("unsupported structured outbound type: {kind}")),
    }
}

fn parse_yaml_value(value: &Value, source: &SourceMeta, state: &mut ParseState) -> bool {
    let Some(proxies) = value.get("proxies").and_then(Value::as_array) else {
        return false;
    };
    for proxy in proxies {
        let kind = proxy
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        let server = proxy.get("server").and_then(Value::as_str).unwrap_or("");
        let port = proxy.get("port").and_then(Value::as_u64).unwrap_or(0);
        let name = proxy
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("noname");
        let uri = match kind.as_str() {
            "ss" => {
                let method = proxy.get("cipher").and_then(Value::as_str).unwrap_or("");
                let pass = proxy.get("password").and_then(Value::as_str).unwrap_or("");
                let auth = general_purpose::STANDARD_NO_PAD.encode(format!("{method}:{pass}"));
                Some(format!("ss://{auth}@{server}:{port}#{name}"))
            }
            "trojan" => proxy
                .get("password")
                .and_then(Value::as_str)
                .map(|p| format!("trojan://{p}@{server}:{port}#{name}")),
            "vless" => proxy
                .get("uuid")
                .and_then(Value::as_str)
                .map(|id| format!("vless://{id}@{server}:{port}#{name}")),
            "hysteria2" | "hy2" => proxy
                .get("password")
                .and_then(Value::as_str)
                .map(|p| format!("hy2://{p}@{server}:{port}#{name}")),
            "socks5" | "socks" => Some(format!("socks5://{server}:{port}#{name}")),
            _ => None,
        };
        state.entries_seen += 1;
        match uri {
            Some(uri) => match parse_uri(&uri, source.clone()) {
                Ok(v) => state.push(v),
                Err(e) => state.bad(e),
            },
            None => state.bad(format!("unsupported Clash proxy type: {kind}")),
        }
    }
    true
}

fn split_candidates(input: &str) -> Vec<&str> {
    input
        .lines()
        .map(str::trim)
        .filter(|v| !v.is_empty() && !v.starts_with('#'))
        .collect()
}
fn has_known_scheme(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    [
        "vless://",
        "vmess://",
        "ss://",
        "trojan://",
        "socks://",
        "socks5://",
        "tuic://",
        "hy2://",
        "hysteria2://",
        "hysteria://",
    ]
    .iter()
    .any(|s| lower.starts_with(s))
}
fn looks_like_yaml(value: &str) -> bool {
    value.contains("proxies:") || value.contains("proxy-providers:")
}
fn decode_probable_base64(value: &str) -> Option<String> {
    if value.len() < 12 || value.len() % 4 == 1 {
        return None;
    }
    let bytes = general_purpose::STANDARD
        .decode(value)
        .or_else(|_| general_purpose::URL_SAFE_NO_PAD.decode(value))
        .ok()?;
    let text = String::from_utf8(bytes).ok()?;
    (has_known_scheme(text.trim()) || text.contains('\n') || text.trim_start().starts_with('{'))
        .then_some(text)
}
fn decode_wrapped(value: &str) -> Option<String> {
    for prefix in ["happ://", "vpn://", "amnezia://"] {
        if let Some(payload) = value.strip_prefix(prefix) {
            return decode_probable_base64(payload);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use neko_domain::{ImportFormat, SourceKind};
    fn meta() -> SourceMeta {
        SourceMeta {
            source_kind: SourceKind::Manual,
            source_name: None,
            imported_at_ms: 0,
            original_format: ImportFormat::Mixed,
        }
    }
    #[test]
    fn parses_vless_and_dedupes() {
        let input = "vless://00000000-0000-0000-0000-000000000001@example.com:443?security=tls#A\nvless://00000000-0000-0000-0000-000000000001@example.com:443?security=tls#B";
        let p = preview_text(input, meta(), SourceLimits::default()).unwrap();
        assert_eq!(p.servers.len(), 1);
        assert_eq!(p.duplicates_in_input, 1);
    }
}
