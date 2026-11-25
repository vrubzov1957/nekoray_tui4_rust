#![forbid(unsafe_code)]

pub mod canonical;
pub mod container;
pub mod detector;
pub mod export;
pub mod normalize;
pub mod protocols;
pub mod source;
pub mod structured;
pub mod zapret;

use crate::{
    container::{decode_base64_text, decode_wrapped_scheme},
    detector::{detect_format, starts_with_ascii_case_insensitive},
    protocols::parse_uri_with_warnings,
    source::{SourceLimits, validate_source},
    structured::{
        StructuredItem, decode_amnezia, decode_happ_payload, parse_clash, parse_legacy_neko_server,
        parse_mieru_json, parse_singbox, parse_xray, strip_happ_metadata,
    },
};
use neko_domain::{
    ErrorCode, ImportFormat, ImportPreview, ImportWarning, InvalidImportEntry, PublicError,
    ServerDraft, SourceMeta,
};
use serde_json::Value;
use std::{collections::HashSet, time::Instant};

pub fn preview_text(
    input: &str,
    source: SourceMeta,
    limits: SourceLimits,
) -> Result<ImportPreview, PublicError> {
    let started = Instant::now();
    let source_kind = source.source_kind;
    let source_bytes = input.len();
    if let Err(error) = validate_source(input, limits) {
        tracing::warn!(
            target: "neko_import::pipeline",
            stage = "validate",
            ?source_kind,
            source_bytes,
            error = %error,
            "import source validation failed"
        );
        return Err(error);
    }
    let detected = detect_format(input);
    let mut state = ParseState::new(detected, limits);
    if let Err(error) = parse_container(input, source, 0, &mut state) {
        tracing::warn!(
            target: "neko_import::pipeline",
            stage = "parse",
            ?source_kind,
            ?detected,
            source_bytes,
            entries_seen = state.entries_seen,
            elapsed_ms = started.elapsed().as_secs_f64() * 1000.0,
            error = %error,
            "import preview failed"
        );
        return Err(error);
    }
    let imported = state.servers.len();
    let invalid = state.invalid.len();
    let duplicates = state.duplicates;
    let warnings = state.warnings.len();
    let found = imported + invalid + duplicates;
    tracing::info!(
        target: "neko_import::pipeline",
        stage = "preview",
        ?source_kind,
        ?detected,
        source_bytes,
        entries_seen = state.entries_seen,
        found,
        imported,
        invalid,
        duplicates,
        warnings,
        elapsed_ms = started.elapsed().as_secs_f64() * 1000.0,
        "import preview completed"
    );
    Ok(ImportPreview {
        token: String::new(),
        detected_format: detected,
        servers: state.servers,
        warnings: state.warnings,
        invalid: state.invalid,
        duplicates_in_input: duplicates,
        found,
        source_kind: None,
        source_name: None,
        source_url: None,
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
    fn push(&mut self, parsed: protocols::ParsedDraft) {
        self.warnings.extend(parsed.warnings);
        if self.seen.insert(parsed.draft.dedupe_key.clone()) {
            self.servers.push(parsed.draft);
        } else {
            self.duplicates += 1;
        }
    }
    fn bad(&mut self, message: String) {
        let index = self.entries_seen.max(1);
        self.invalid.push(InvalidImportEntry {
            index,
            reason_code: "parse_failed".into(),
            message: sanitize_message(message),
        });
    }
    fn bump(&mut self) -> Result<(), PublicError> {
        if self.entries_seen >= self.limits.max_entries {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                "import entry count exceeds limit",
            ));
        }
        self.entries_seen += 1;
        Ok(())
    }
    fn structured(&mut self, items: Vec<StructuredItem>) -> Result<(), PublicError> {
        for item in items {
            match item {
                StructuredItem::Server(v) => {
                    self.bump()?;
                    self.push(v);
                }
                StructuredItem::Warning(w) => self.warnings.push(w),
                StructuredItem::Invalid(e) => {
                    self.bump()?;
                    self.bad(e);
                }
            }
        }
        Ok(())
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

    if matches!(state.detected, ImportFormat::Amnezia)
        || starts_with_ascii_case_insensitive(trimmed, "vpn://")
        || starts_with_ascii_case_insensitive(trimmed, "amnezia://")
    {
        match decode_amnezia(trimmed, &source) {
            Ok(items) => {
                state.structured(items)?;
                return Ok(());
            }
            Err(e) => {
                state.bump()?;
                state.bad(e);
                return Ok(());
            }
        }
    }

    // A `wg-quick`/AmneziaWG file is a proxy node like any other the smart importer accepts. The
    // detector names it by structure; a mixed paste that merely *contains* one is not treated as a
    // file, because the `[Interface]` section is the whole unit and it cannot be extracted from a
    // line list safely.
    if matches!(state.detected, ImportFormat::AmneziaWg)
        || crate::protocols::wgconf::looks_like_wg_quick(trimmed)
    {
        match crate::protocols::wgconf::parse_amnezia_wg(trimmed, &source) {
            Ok(parsed) => {
                state.structured(vec![StructuredItem::Server(parsed)])?;
                return Ok(());
            }
            Err(e) => {
                state.bump()?;
                state.bad(e);
                return Ok(());
            }
        }
    }

    if matches!(state.detected, ImportFormat::Zapret)
        || crate::zapret::codec::is_zapret_uri(trimmed)
    {
        // Deliberately not an error: a `zapret://` link reaching the *server* importer means the
        // caller routed it wrong, and saying so plainly is more useful than a parse failure about
        // a missing proxy scheme. The strategy pipeline is `AppService`'s `ZapretCommand::*`.
        state.warnings.push(ImportWarning {
            code: "zapret_strategy_not_a_server".into(),
            message: "this input is a zapret DPI-bypass strategy, not a proxy node; import it into a zapret group".into(),
        });
        return Ok(());
    }

    if starts_with_ascii_case_insensitive(trimmed, "happ://") {
        match decode_happ_payload(trimmed) {
            Ok(Some(inner)) => return parse_container(&inner, source, depth + 1, state),
            Ok(None) => {
                state.warnings.push(ImportWarning { code: "happ_routing_profile".into(), message: "Happ routing profile detected; server importer does not convert routing profiles into proxy nodes".into() });
                return Ok(());
            }
            Err(e) => {
                state.bump()?;
                state.bad(e);
                return Ok(());
            }
        }
    }

    // `mieru`'s protobuf link is not a URL a generic parser can read: it is opaque base64. It is
    // decoded here so one link with several profiles becomes several nodes (`ADR-0251`).
    if starts_with_ascii_case_insensitive(trimmed, "mieru://") {
        match crate::protocols::mieru::parse_mieru_items(trimmed, &source) {
            Ok(drafts) => {
                let items = drafts
                    .into_iter()
                    .map(StructuredItem::Server)
                    .collect::<Vec<_>>();
                state.structured(items)?;
                return Ok(());
            }
            Err(error) => {
                state.bump()?;
                state.bad(error);
                return Ok(());
            }
        }
    }

    let json_candidate = matches!(
        state.detected,
        ImportFormat::SingBoxJson | ImportFormat::XrayJson | ImportFormat::NekoJson
    ) || trimmed.starts_with('{')
        || trimmed.starts_with('[');
    if json_candidate {
        match serde_json::from_str::<Value>(trimmed) {
            Ok(value) => {
                if let Some(items) = parse_singbox(&value, &source) {
                    state.structured(items)?;
                    return Ok(());
                }
                if let Some(items) = parse_xray(&value, &source) {
                    state.structured(items)?;
                    return Ok(());
                }
                if let Some(items) = parse_mieru_json(&value, &source) {
                    state.structured(items)?;
                    return Ok(());
                }
                if parse_neko_json(&value, &source, state)? {
                    return Ok(());
                }
            }
            Err(error) => state.warnings.push(ImportWarning {
                code: "json_parse_fallback".into(),
                message: format!(
                    "structured JSON parse failed; trying bounded mixed-text recovery: {error}"
                ),
            }),
        }
    }

    if matches!(state.detected, ImportFormat::ClashYaml) || looks_like_yaml(trimmed) {
        match yaml_serde::from_str::<Value>(trimmed) {
            Ok(value) => {
                if let Some(items) = parse_clash(&value, &source) {
                    state.structured(items)?;
                    return Ok(());
                }
            }
            Err(e) => state.warnings.push(ImportWarning {
                code: "yaml_parse_fallback".into(),
                message: format!("structured YAML parse failed; trying mixed-text extraction: {e}"),
            }),
        }
    }

    if let Some(inner) = decode_wrapped(trimmed) {
        return parse_container(&inner, source, depth + 1, state);
    }

    let (without_happ_meta, meta_warnings) = strip_happ_metadata(trimmed);
    state.warnings.extend(meta_warnings);
    let candidates = extract_candidates(&without_happ_meta);
    if candidates.len() == 1
        && !has_known_scheme(&candidates[0])
        && let Some(decoded) = decode_probable_base64(&candidates[0])
    {
        return parse_container(&decoded, source, depth + 1, state);
    }
    if candidates.is_empty() {
        if let Some(decoded) = decode_probable_base64(trimmed) {
            return parse_container(&decoded, source, depth + 1, state);
        }
        state.bump()?;
        state.bad("no supported proxy entries found".into());
        return Ok(());
    }
    for candidate in candidates {
        if candidate.len() > state.limits.max_line_bytes {
            state.bump()?;
            state.bad("entry exceeds 64 KiB limit".into());
            continue;
        }
        if !has_known_scheme(&candidate) {
            if let Some(decoded) = decode_probable_base64(&candidate) {
                parse_container(&decoded, source.clone(), depth + 1, state)?;
                continue;
            }
            continue;
        }
        state.bump()?;
        match parse_uri_with_warnings(&candidate, source.clone()) {
            Ok(v) => state.push(v),
            Err(e) => state.bad(e),
        }
    }
    Ok(())
}

fn parse_neko_json(
    value: &Value,
    source: &SourceMeta,
    state: &mut ParseState,
) -> Result<bool, PublicError> {
    if let Some(groups) = value.get("groups").and_then(Value::as_array) {
        // Versioned application export is accepted by the generic import pipeline. Preview/apply
        // targets the currently selected destination group, so grouping is deliberately flattened
        // here; a full multi-group restore belongs to the dedicated backup-restore command.
        state.warnings.push(ImportWarning { code: "backup_groups_flattened".into(), message: "versioned backup JSON detected; generic import flattens its server groups into the selected destination group".into() });
        let mut recognized = false;
        for group in groups {
            let Some(items) = group.get("servers").and_then(Value::as_array) else {
                continue;
            };
            recognized = true;
            parse_neko_server_items(items, source, state)?;
        }
        return Ok(recognized);
    }
    let Some(items) = value.get("servers").and_then(Value::as_array) else {
        return Ok(false);
    };
    parse_neko_server_items(items, source, state)?;
    Ok(true)
}

fn parse_neko_server_items(
    items: &[Value],
    source: &SourceMeta,
    state: &mut ParseState,
) -> Result<(), PublicError> {
    for item in items {
        state.bump()?;
        if let Some(uri) = item.as_str() {
            match parse_uri_with_warnings(uri, source.clone()) {
                Ok(v) => state.push(v),
                Err(e) => state.bad(e),
            }
        } else if let Ok(draft) = serde_json::from_value::<ServerDraft>(item.clone()) {
            state.push(protocols::ParsedDraft {
                draft,
                warnings: Vec::new(),
            });
        } else {
            match parse_legacy_neko_server(item, source) {
                Ok(parsed) => state.push(parsed),
                Err(error) => state.bad(error),
            }
        }
    }
    Ok(())
}

const PROXY_SCHEMES: &[&str] = &[
    "vless://",
    "vmess://",
    "ss://",
    "trojan://",
    "socks://",
    "socks5://",
    "socks4://",
    "socks4a://",
    "tuic://",
    "hy2://",
    "hysteria2://",
    "hysteria://",
    "http://",
    "https://",
    // WireGuard is intentionally detected and surfaced as unsupported instead of being silently
    // dropped. It is not an MVP ServerSpec/runtime protocol (handbook §14.3).
    "wireguard://",
    // Mieru's two share forms. `mieru://` is decoded by a dedicated branch before candidate
    // extraction, but `mierus://` is a normal hierarchical URL and reaches the URI parser through
    // the candidate list. Without these entries a line that the detector correctly names `Uri`
    // is dropped as "no supported proxy entries found".
    "mieru://",
    "mierus://",
];

fn extract_candidates(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in input.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // Match the field-tested Go importer: when a physical line itself begins with a
        // supported share URI, keep the complete line as one candidate. In particular this
        // preserves raw spaces in URI fragments/display names instead of truncating at the first
        // whitespace. Embedded/multi-URI lines still use the bounded scanner below.
        if has_known_scheme(line) {
            let candidate = trim_proxy_candidate(line);
            if !candidate.is_empty() {
                out.push(candidate.to_owned());
            }
            continue;
        }

        let mut starts = Vec::new();
        for &scheme in PROXY_SCHEMES {
            let mut from = 0usize;
            while let Some(relative) = find_ascii_case_insensitive(&line[from..], scheme) {
                let start = from + relative;
                // The short `ss://` scheme is a suffix of `vless://`. Treat a scheme as a
                // candidate only at a word boundary, matching the legacy importer.
                if is_scheme_boundary(line, start) {
                    starts.push(start);
                }
                from = start.saturating_add(scheme.len());
                if from >= line.len() {
                    break;
                }
            }
        }
        if starts.is_empty() {
            if looks_like_base64_token(line) {
                out.push(line.to_owned());
            }
            continue;
        }
        starts.sort_unstable();
        starts.dedup();
        for (idx, start) in starts.iter().copied().enumerate() {
            let end = starts.get(idx + 1).copied().unwrap_or(line.len());
            let chunk = trim_proxy_candidate(&line[start..end]);
            let chunk = chunk.split_whitespace().next().unwrap_or(chunk);
            if !chunk.is_empty() {
                out.push(chunk.to_owned());
            }
        }
    }
    out
}

fn trim_proxy_candidate(value: &str) -> &str {
    value
        .trim()
        .trim_matches(|character: char| matches!(character, '"' | '\'' | '`'))
        .trim_end_matches(|character: char| {
            character.is_whitespace()
                || matches!(character, '.' | ',' | ';' | ')' | ']' | '}' | '>')
        })
        .trim()
}

fn find_ascii_case_insensitive(value: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    value
        .as_bytes()
        .windows(needle.len())
        .position(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
}

fn is_scheme_boundary(input: &str, byte_index: usize) -> bool {
    if byte_index == 0 {
        return true;
    }
    input
        .get(..byte_index)
        .and_then(|prefix| prefix.chars().next_back())
        .is_none_or(|ch| !(ch.is_alphanumeric() || ch == '_'))
}

fn has_known_scheme(value: &str) -> bool {
    let value = value.trim_start();
    PROXY_SCHEMES
        .iter()
        .any(|scheme| starts_with_ascii_case_insensitive(value, scheme))
}
fn looks_like_yaml(value: &str) -> bool {
    value.contains("proxies:") || value.contains("proxy-providers:")
}
fn looks_like_base64_token(value: &str) -> bool {
    value.len() >= 12
        && !value.chars().any(char::is_whitespace)
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '-' | '_'))
}
fn decode_probable_base64(value: &str) -> Option<String> {
    let compact: String = value.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if !looks_like_base64_token(&compact) {
        return None;
    }
    decoded_container_text(decode_base64_text(&compact)?)
}
fn decode_wrapped(value: &str) -> Option<String> {
    if !(starts_with_ascii_case_insensitive(value, "base64://")
        || starts_with_ascii_case_insensitive(value, "b64://"))
    {
        return None;
    }
    decoded_container_text(decode_wrapped_scheme(value)?)
}
fn decoded_container_text(text: String) -> Option<String> {
    if text.len() > 64 * 1024 * 1024 {
        return None;
    }
    if has_known_scheme(text.trim())
        || text.contains('\n')
        || text.trim_start().starts_with('{')
        || looks_like_yaml(&text)
        || looks_like_base64_token(text.trim())
    {
        Some(text)
    } else {
        None
    }
}
fn sanitize_message(mut message: String) -> String {
    if message.len() > 500 {
        message.truncate(500);
        message.push('…');
    }
    message.replace(['\n', '\r'], " ")
}

#[cfg(test)]
mod tests {
    use super::*;
    fn source() -> SourceMeta {
        SourceMeta {
            source_kind: neko_domain::SourceKind::Manual,
            source_name: None,
            imported_at_ms: 0,
            original_format: ImportFormat::Mixed,
        }
    }

    /// The wire form Amnezia writes for a `vpn://` export: base64url(4-byte length + zlib JSON).
    fn vpn_payload(value: &Value) -> String {
        use base64::{Engine as _, engine::general_purpose};
        use flate2::{Compression, write::ZlibEncoder};
        use std::io::Write as _;

        let text = serde_json::to_vec(value).expect("JSON");
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&text).expect("zlib");
        let compressed = encoder.finish().expect("zlib finish");
        let mut raw = u32::try_from(text.len())
            .expect("a small fixture")
            .to_be_bytes()
            .to_vec();
        raw.extend(compressed);
        format!("vpn://{}", general_purpose::URL_SAFE_NO_PAD.encode(raw))
    }
    #[test]
    fn mixed_text_extracts_embedded_uri() {
        let p=preview_text("prefix vless://00000000-0000-0000-0000-000000000001@example.com:443?security=tls#x suffix",source(),SourceLimits::default()).expect("preview");
        assert_eq!(p.servers.len(), 1);
    }

    /// `mierus://` is a normal URI, not the opaque protobuf `mieru://` form. The detector knew
    /// the scheme but the candidate scanner did not, so a line the detector named `Uri` was
    /// dropped as "no supported proxy entries found" before the URI parser ever saw it.
    #[test]
    fn mierus_share_link_reaches_the_uri_parser() {
        let input = "mierus://primary:HNOfSCJDgjBrKWpGWnyZuBC6UFqM0EX4vOVBTVzqR1w=@203.0.113.10:24443?mtu=1280&port=24443&profile=mu1&protocol=UDP#mu1";
        let p = preview_text(input, source(), SourceLimits::default()).expect("preview");
        assert_eq!(p.servers.len(), 1, "invalid={:?}", p.invalid);
        assert!(p.invalid.is_empty(), "invalid={:?}", p.invalid);
    }

    /// A `.conf` is a file the smart importer understands as well as JSON or a URI list. The preview
    /// names the format, produces one `Wg` draft and keeps the parser's warnings.
    #[test]
    fn an_amneziawg_conf_previews_as_one_wgx_node() {
        let conf = "\
[Interface]
PrivateKey = <placeholder-not-a-real-key>
Address = 10.99.0.2, fd00:1234:5678:9abc::2
MTU = 1280
S1 = 0
Jc = 4
Jmin = 40
Jmax = 70
H1 = 1
H2 = 2
H3 = 3
H4 = 4
I1 = <b 0xc0ffee00a1b2c3d4e5f6>

[Peer]
PublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 198.51.100.7:51820
";
        let preview = preview_text(conf, source(), SourceLimits::default()).expect("preview");
        assert_eq!(preview.detected_format, ImportFormat::AmneziaWg);
        assert_eq!(preview.servers.len(), 1, "{:?}", preview.invalid);
        let draft = &preview.servers[0];
        assert!(matches!(draft.spec, neko_domain::ServerSpec::Wg(_)));
        assert_eq!(
            draft.spec.endpoint().port,
            51820,
            "the node is the tunnel, not a loopback sidecar"
        );
    }

    /// A `.conf` whose `S` is non-zero is `AmneziaWG`, not a `WireGuard` node with junk. It imports as
    /// an `Awg` draft with the field preserved — refusing it, or silently de-obfuscating it into a
    /// `Wg`, would be a tunnel that looks configured and never completes a handshake (`ADR-0209`).
    #[test]
    fn an_awg_server_conf_previews_as_an_awg_node_with_its_obfuscation() {
        let conf = "\
[Interface]
PrivateKey = <placeholder>
Address = 10.99.0.2
S1 = 32
H1 = 7
I1 = <b 0x00ff>

[Peer]
PublicKey = AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=
Endpoint = 192.0.2.1:51820
";
        let preview = preview_text(conf, source(), SourceLimits::default()).expect("preview");
        assert_eq!(preview.servers.len(), 1, "{:?}", preview.invalid);
        assert!(preview.invalid.is_empty(), "{:?}", preview.invalid);
        let draft = &preview.servers[0];
        match &draft.spec {
            neko_domain::ServerSpec::Awg(node) => {
                assert_eq!(node.obfuscation.s1, Some(32));
                assert_eq!(
                    node.obfuscation
                        .h1
                        .as_ref()
                        .map(neko_domain::WgRange::as_str),
                    Some("7")
                );
                assert_eq!(node.obfuscation.i1.as_deref(), Some("<b 0x00ff>"));
            }
            other => panic!("expected an AmneziaWG spec, got {other:?}"),
        }
    }

    /// The WARP acquisition path stays stricter than the importer: a node it writes into the WARP
    /// group must be a Cloudflare device, so an AWG profile is refused **there** by name.
    #[test]
    fn the_warp_acquisition_path_still_refuses_awg_parameters() {
        let conf = "\
[Interface]
PrivateKey = <placeholder>
Address = 10.99.0.2
S1 = 32

[Peer]
PublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=
Endpoint = 198.51.100.7:2408
";
        let error = neko_domain::wgconf::parse(conf).expect_err("WARP acquisition refuses AWG");
        assert!(
            error.message.contains("AmneziaWG") || error.message.contains("S1"),
            "{error:?}"
        );
    }

    /// A 3.1 `vpn://` export writes its AWG client config as a JSON object under `last_config`,
    /// whose `config` member is the `wg-quick` text. The buffer path must reach the same parser and
    /// the same backend the `.conf` path does (`ADR-0209`).
    #[test]
    fn a_vpn_export_with_a_json_awg_last_config_previews_as_awg_on_lx() {
        let conf = "\
[Interface]
PrivateKey = <placeholder-not-a-real-key>
Address = 10.8.1.7/32
S1 = 105
S2 = 23
S3 = 40
S4 = 12
H1 = 7
HeaderProtectionKey = <placeholder-header-protection-key>

[Peer]
PublicKey = AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyA=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 198.51.100.9:37330
";
        let text = vpn_payload(&serde_json::json!({
            "format_version": 2,
            "description": "awg-3.1",
            "defaultContainer": "amnezia-awg2",
            "containers": [{
                "container": "amnezia-awg2",
                "awg": {
                    "port": "37330",
                    "last_config": serde_json::json!({
                        "config": conf,
                        "client_ip": "10.8.1.7"
                    })
                    .to_string()
                }
            }]
        }));
        let preview = preview_text(&text, source(), SourceLimits::default()).expect("preview");
        assert_eq!(preview.detected_format, ImportFormat::Amnezia);
        assert_eq!(preview.servers.len(), 1, "{:?}", preview.invalid);
        let draft = &preview.servers[0];
        assert_eq!(
            draft.spec.required_backend(),
            neko_domain::RequiredBackend::SingBoxLx
        );
        let neko_domain::ServerSpec::Awg(node) = &draft.spec else {
            panic!("expected AWG");
        };
        assert_eq!(node.obfuscation.s1, Some(105));
        assert_eq!(
            node.obfuscation
                .h1
                .as_ref()
                .map(neko_domain::WgRange::as_str),
            Some("7")
        );
    }

    /// The same container shape with **vanilla** `WireGuard` (`S = 0`, `H = 1..4`) is a `Wg` on
    /// Xray, not an AWG node on lx: the two exports differ by their fields, not by their extension.
    #[test]
    fn a_vpn_export_with_a_vanilla_wireguard_last_config_previews_as_wgx() {
        let conf = "\
[Interface]
PrivateKey = <placeholder-not-a-real-key>
Address = 172.16.0.2/32
S1 = 0
H1 = 1
H2 = 2
H3 = 3
H4 = 4
Jc = 4

[Peer]
PublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 198.51.100.7:51820
";
        let text = vpn_payload(&serde_json::json!({
            "format_version": 1,
            "defaultContainer": "amnezia-awg2",
            "containers": [{
                "container": "amnezia-awg2",
                "awg": { "port": "51820", "last_config": conf }
            }]
        }));
        let preview = preview_text(&text, source(), SourceLimits::default()).expect("preview");
        assert_eq!(preview.servers.len(), 1, "{:?}", preview.invalid);
        let draft = &preview.servers[0];
        assert!(matches!(draft.spec, neko_domain::ServerSpec::Wg(_)));
        assert_ne!(
            draft.spec.required_backend(),
            neko_domain::RequiredBackend::SingBoxLx
        );
    }

    /// A `vpn://` export may carry an **Xray** connection instead of a `WireGuard` one. The container
    /// is selected by which side has a `last_config`, not by the file's extension: a VLESS/REALITY
    /// outbound must preview as a `Vless` node (the backend then follows its own fields).
    #[test]
    fn a_vpn_export_with_an_xray_last_config_previews_as_its_outbound() {
        let xray = serde_json::json!({
            "outbounds": [{
                "protocol": "vless",
                "settings": { "vnext": [{
                    "address": "example.com",
                    "port": 443,
                    "users": [{ "id": "00000000-0000-4000-8000-000000000001" }]
                }]},
                "streamSettings": {
                    "network": "tcp",
                    "security": "reality",
                    "realitySettings": {
                        "fingerprint": "chrome",
                        "publicKey": "cHVibGljLWtleS1wbGFjZWhvbGRlcg",
                        "serverName": "www.example.com",
                        "shortId": "5e8d7042c78a8a41"
                    }
                }
            }]
        });
        let text = vpn_payload(&serde_json::json!({
            "format_version": 1,
            "description": "xray-export",
            "defaultContainer": "amnezia-xray",
            "containers": [{
                "container": "amnezia-xray",
                "xray": { "port": "443", "last_config": xray.to_string() }
            }]
        }));
        let preview = preview_text(&text, source(), SourceLimits::default()).expect("preview");
        assert_eq!(preview.detected_format, ImportFormat::Amnezia);
        assert_eq!(preview.servers.len(), 1, "{:?}", preview.invalid);
        assert!(matches!(
            preview.servers[0].spec,
            neko_domain::ServerSpec::Vless(_)
        ));
        assert_ne!(
            preview.servers[0].spec.required_backend(),
            neko_domain::RequiredBackend::SingBoxLx
        );
    }

    /// A `zapret://` link handed to the *server* importer is routed out with a warning rather than
    /// a parse error: the caller picked the wrong pipeline, and saying so plainly is more useful
    /// than a complaint about a missing proxy scheme (handbook §14.1).
    #[test]
    fn a_zapret_link_is_reported_as_a_strategy_rather_than_a_broken_proxy() {
        let link = crate::zapret::codec::encode(&crate::zapret::test_support::spec_fixture())
            .expect("encode");
        let preview = preview_text(&link, source(), SourceLimits::default()).expect("preview");
        assert!(preview.servers.is_empty());
        assert_eq!(preview.detected_format, ImportFormat::Zapret);
        assert!(
            preview
                .warnings
                .iter()
                .any(|warning| warning.code == "zapret_strategy_not_a_server")
        );
        assert!(
            preview.invalid.is_empty(),
            "a strategy is not an invalid proxy entry"
        );
    }

    #[test]
    fn malformed_json_falls_back_to_embedded_uri_recovery() {
        let input = r#"{"broken": [ prefix vless://00000000-0000-0000-0000-000000000001@example.com:443?security=tls#x suffix"#;
        let preview = preview_text(input, source(), SourceLimits::default()).expect("preview");
        assert_eq!(preview.servers.len(), 1);
        assert!(
            preview
                .warnings
                .iter()
                .any(|warning| warning.code == "json_parse_fallback")
        );
    }

    #[test]
    fn xray_required_vless_semantics_survive_import_classification() {
        let preview = preview_text(
            "vless://00000000-0000-0000-0000-000000000001@example.com:443?security=tls&flow=xtls-rprx-vision-udp443#xray-flow",
            source(),
            SourceLimits::default(),
        )
        .expect("xray preview");
        assert_eq!(preview.servers.len(), 1);
        assert_eq!(
            preview.servers[0].spec.required_backend(),
            neko_domain::RequiredBackend::Xray
        );
        assert!(preview.servers[0].compatibility.is_supported());
    }

    #[test]
    fn leading_uri_line_preserves_spaces_in_fragment_name() {
        let uri = "vless://00000000-0000-0000-0000-000000000001@example.com:443?security=tls#Field Node Name";
        let candidates = extract_candidates(uri);
        assert_eq!(candidates, vec![uri.to_owned()]);
    }

    #[test]
    fn leading_uri_line_trims_trailing_wrapper_punctuation() {
        let candidates = extract_candidates(
            "  vless://00000000-0000-0000-0000-000000000001@example.com:443?security=tls#Node Name;  ",
        );
        assert_eq!(
            candidates,
            vec![
                "vless://00000000-0000-0000-0000-000000000001@example.com:443?security=tls#Node Name"
                    .to_owned(),
            ]
        );
    }

    #[test]
    fn vless_candidate_is_not_split_by_embedded_ss_scheme_suffix() {
        let candidates = extract_candidates(
            "prefix vless://00000000-0000-0000-0000-000000000001@example.com:443?security=tls#x suffix",
        );
        assert_eq!(candidates.len(), 1);
        assert!(candidates[0].starts_with("vless://"));
    }

    #[test]
    fn malformed_wireguard_is_reported_instead_of_silently_ignored() {
        // WireGuard is imported as `Wg` now (badge `WGx`), so the refusal is about the missing device
        // material, not about the scheme.
        let preview = preview_text(
            "wireguard://example.invalid/config",
            source(),
            SourceLimits::default(),
        )
        .expect("preview");
        assert_eq!(preview.servers.len(), 0);
        assert_eq!(preview.invalid.len(), 1);
        assert!(
            preview.invalid[0]
                .message
                .contains("private key is missing"),
            "{}",
            preview.invalid[0].message
        );
    }
    #[test]
    fn legacy_nekotui_json_server_is_mapped() {
        let input = r#"{"app":"nekotui","schema":"nekotui.config","version":1,"groups":[{"name":"legacy","servers":[{"name":"old","type":"vless","address":"example.com","port":443,"uuid":"00000000-0000-0000-0000-000000000001","network":"websocket","security":"tls","sni":"example.com","path":"/ws"}]}]}"#;
        let preview =
            preview_text(input, source(), SourceLimits::default()).expect("legacy preview");
        assert_eq!(preview.servers.len(), 1);
        assert!(
            preview
                .warnings
                .iter()
                .any(|warning| warning.code == "legacy_nekotui_json_mapped")
        );
        assert_eq!(preview.servers[0].name, "old");
    }

    fn fixture(name: &str) -> String {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/import")
            .join(name)
            .join("input.txt");
        std::fs::read_to_string(root).expect("fixture")
    }

    #[test]
    fn compatibility_fixture_corpus_maps_supported_shapes() {
        let cases = [
            ("vless-reality-ws", 1usize, 0usize),
            ("clash-mihomo", 2, 0),
            ("singbox-json", 2, 0),
            ("xray-json", 1, 0),
            ("nested-base64", 1, 0),
            ("vless-opaque-base64", 1, 0),
            ("malformed-partial", 2, 1),
            ("aggregator-artifacts", 11, 2),
            ("latin1-mojibake", 40, 0),
        ];
        for (name, valid, invalid) in cases {
            let preview = preview_text(&fixture(name), source(), SourceLimits::default())
                .unwrap_or_else(|error| panic!("{name}: {}", error.message));
            assert_eq!(preview.servers.len(), valid, "valid count for {name}");
            assert_eq!(preview.invalid.len(), invalid, "invalid count for {name}");
        }
    }

    /// Subscription aggregators mangle share links in a handful of repeatable ways. Every shape in
    /// this fixture was observed in a real multi-megabyte subscription dump, and each one must be
    /// repaired rather than rejected — except the two whose intent is genuinely unrecoverable.
    #[test]
    fn aggregator_artifacts_are_repaired_instead_of_rejected() {
        let preview = preview_text(
            &fixture("aggregator-artifacts"),
            source(),
            SourceLimits::default(),
        )
        .expect("aggregator preview");
        assert_eq!(preview.found, 13);
        assert_eq!(preview.servers.len(), 11);
        assert_eq!(preview.invalid.len(), 2);

        for code in ["repair_html_entities", "repair_scheme_mislabel"] {
            assert!(
                preview.warnings.iter().any(|warning| warning.code == code),
                "missing warning {code}"
            );
        }

        // A channel tag glued onto the transport value must not change the transport.
        assert_eq!(
            transport_of(&preview, "CA-29052"),
            Some(neko_domain::Transport::Tcp)
        );
        assert_eq!(
            transport_of(&preview, "AM-17"),
            Some(neko_domain::Transport::Tcp)
        );
        assert_eq!(
            transport_of(&preview, "CO-116"),
            Some(neko_domain::Transport::Tcp)
        );
        assert!(matches!(
            transport_of(&preview, "EE-589"),
            Some(neko_domain::Transport::WebSocket { .. })
        ));

        // XHTTP is preserved as a typed transport and classified onto the `sing-box-lx` sidecar
        // instead of being rejected, because stock sing-box cannot carry it.
        let xhttp = preview
            .servers
            .iter()
            .find(|server| server.name.ends_with("LV-1247"))
            .expect("xhttp node");
        let neko_domain::ServerSpec::Vless(spec) = &xhttp.spec else {
            panic!("expected VLESS");
        };
        assert_eq!(
            spec.transport,
            neko_domain::Transport::Xhttp {
                path: "/SecondPart".into(),
                host: None,
                mode: neko_domain::XhttpMode::Auto,
                extra: None,
            }
        );
        assert_eq!(
            xhttp.spec.required_backend(),
            neko_domain::RequiredBackend::SingBoxLx
        );

        // `&amp;` hides `pbk=`, which used to be reported as a missing Reality public key.
        let reality = preview
            .servers
            .iter()
            .find(|server| server.name.ends_with("LV-1332"))
            .expect("reality node");
        let neko_domain::ServerSpec::Vless(spec) = &reality.spec else {
            panic!("expected VLESS");
        };
        assert_eq!(spec.tls.mode, neko_domain::TlsMode::Reality);
        assert!(
            spec.tls
                .reality
                .as_ref()
                .is_some_and(|reality| !reality.public_key.is_empty())
        );

        // A VLESS link mislabeled `ss://` must come back as VLESS, not as a Shadowsocks node.
        let relabeled = preview
            .servers
            .iter()
            .find(|server| server.name.ends_with("SE-1893"))
            .expect("relabeled node");
        assert!(matches!(relabeled.spec, neko_domain::ServerSpec::Vless(_)));

        let reasons: Vec<&str> = preview
            .invalid
            .iter()
            .map(|entry| entry.message.as_str())
            .collect();
        assert!(
            reasons
                .iter()
                .any(|reason| reason.contains("must be a UUID"))
        );
        assert!(
            reasons
                .iter()
                .any(|reason| reason.contains("Reality public key is missing"))
        );
    }

    /// A provider that pipes UTF-8 through a single-byte decoder bakes the damage into the file:
    /// every byte of a multi-byte sequence survives as a `U+00xx` character. A real 1.32 M character
    /// subscription arrived this way with 2,366 C1 controls inside its display names and was refused
    /// as binary. The fixture reproduces the shape end to end: the decode stage must restore the
    /// runs, the sanitizer must still catch the one run that cannot be restored, and every entry
    /// must survive.
    #[test]
    fn latin1_mojibake_is_restored_before_the_control_census() {
        let raw = fixture("latin1-mojibake");
        let decoded = crate::source::decode_text_bytes(raw.as_bytes(), SourceLimits::default())
            .expect("the mojibake fixture must decode instead of being refused as binary");
        assert_eq!(decoded.encoding, "utf-8");
        assert!(decoded.repaired_mojibake > 0);
        assert_eq!(decoded.sanitized_controls, 1);

        let preview = preview_text(&decoded.text, source(), SourceLimits::default())
            .expect("the restored fixture must preview");
        assert_eq!(preview.found, 40);
        assert_eq!(preview.servers.len(), 40);
        assert!(preview.invalid.is_empty());

        // The flag emoji that a single-byte decoder had turned into eight latin-1 characters is
        // restored to the two regional-indicator code points it was written as. `normalize_name`
        // collapses such a pair into `[RU]`, which is only reachable if the repair ran first —
        // the mojibake characters are not regional indicators and would have passed through as
        // literal `ð`/C1 noise instead.
        let restored = preview
            .servers
            .iter()
            .find(|server| server.name.contains("synthetic-00"))
            .expect("first fixture node");
        assert!(
            restored.name.starts_with("[RU]"),
            "unexpected restored name: {:?}",
            restored.name
        );

        // The one run that does not re-validate as UTF-8 is left to the sanitizer rather than
        // guessed at, and the node is still importable.
        let damaged = preview
            .servers
            .iter()
            .find(|server| server.name.contains("synthetic-38"))
            .expect("damaged fixture node");
        assert!(damaged.name.contains('\u{FFFD}'));
    }

    fn transport_of(preview: &ImportPreview, name_suffix: &str) -> Option<neko_domain::Transport> {
        let server = preview
            .servers
            .iter()
            .find(|server| server.name.ends_with(name_suffix))?;
        match &server.spec {
            neko_domain::ServerSpec::Vless(spec) => Some(spec.transport.clone()),
            neko_domain::ServerSpec::Vmess(spec) => Some(spec.transport.clone()),
            neko_domain::ServerSpec::Trojan(spec) => Some(spec.transport.clone()),
            _ => None,
        }
    }

    #[test]
    fn reality_fixture_applies_alias_repairs_without_guessing_unknown_transport() {
        let preview = preview_text(
            &fixture("vless-reality-ws"),
            source(),
            SourceLimits::default(),
        )
        .expect("reality preview");
        assert!(
            preview
                .warnings
                .iter()
                .any(|warning| warning.code == "repair_fingerprint_randomized")
        );
        let neko_domain::ServerSpec::Vless(vless) = &preview.servers[0].spec else {
            panic!("expected VLESS");
        };
        assert_eq!(vless.endpoint.port, 443);
        assert_eq!(vless.tls.utls_fingerprint.as_deref(), Some("random"));
        assert_eq!(
            vless
                .tls
                .reality
                .as_ref()
                .and_then(|r| r.short_id.as_deref()),
            Some("0a0b")
        );
        assert!(matches!(
            vless.transport,
            neko_domain::Transport::WebSocket { .. }
        ));
    }

    #[test]
    fn supported_shadowsocks_plugin_is_runtime_compatible() {
        let preview = preview_text(&fixture("clash-mihomo"), source(), SourceLimits::default())
            .expect("clash preview");
        let plugin = preview
            .servers
            .iter()
            .find(|server| server.name == "clash-ss-plugin")
            .expect("plugin server");
        assert!(matches!(
            plugin.compatibility,
            neko_domain::RuntimeCompatibility::Supported
        ));
        let neko_domain::ServerSpec::Shadowsocks(spec) = &plugin.spec else {
            panic!("expected Shadowsocks");
        };
        assert_eq!(spec.plugin.as_deref(), Some("v2ray-plugin"));
        assert_eq!(spec.plugin_opts.as_deref(), Some("mode=websocket"));
    }
}
