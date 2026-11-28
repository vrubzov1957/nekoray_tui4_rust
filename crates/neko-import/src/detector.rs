use neko_domain::ImportFormat;

/// Every scheme the URI stage must see, in one list.
///
/// `detect_format` classifies a paste by it, and `extract_candidates` finds the links inside a
/// mixed paste by the same list. They used to be two lists; the extractor's copy lacked `anytls://`
/// and the `naive` family, so a perfectly valid AnyTLS link was classified `Uri` and then dropped
/// as "no supported proxy entries found" (`ADR-0257`). Refused schemes are in the list on purpose:
/// they reach the parser, which refuses them **by name** instead of the paste silently losing the
/// line.
pub(crate) const URI_SCHEMES: &[&str] = &[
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
    "wireguard://",
    "anytls://",
    // Plain forward proxies. The URI parser requires an explicit port, so a web URL is not
    // mistaken for a node.
    "http://",
    "https://",
    // NaiveProxy has two scheme spellings, and the bare form is accepted by some clients.
    "naive://",
    "naive+https://",
    "naive+quic://",
    // `mieru`'s two share forms (`ADR-0251`). The protobuf form is decoded locally; the readable
    // form is a native parser. The remaining schemes are recognised so the importer can refuse
    // them by name instead of misclassifying a line as Base64 or Mixed text.
    "mieru://",
    "mierus://",
    "juicity://",
    "ssr://",
    "tg://",
];

/// Cheap first-stage classifier. It deliberately avoids allocating a lower-cased copy of the
/// whole subscription: multi-megabyte URI lists are the common path and should stay O(n) with a
/// tiny constant. Structured parsers and Base64 decoding are deferred to the container stage.
#[must_use]
pub fn detect_format(input: &str) -> ImportFormat {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return ImportFormat::Mixed;
    }
    if starts_with_ascii_case_insensitive(trimmed, "happ://") {
        return ImportFormat::Happ;
    }
    // A zapret strategy is not a proxy node and takes a different pipeline entirely (handbook
    // §14.1). Classifying it here is what lets the control layer route the input instead of the
    // server importer reporting "no supported proxy entries found".
    if starts_with_ascii_case_insensitive(trimmed, crate::zapret::codec::ZAPRET_SCHEME) {
        return ImportFormat::Zapret;
    }
    // A `wg-quick`/AmneziaWG file is recognised by its structure, not by a path extension: the
    // importer also sees pasted text. The parser and the acquisition path share the grammar
    // (`neko_domain::wgconf`), so this branch only decides which pipeline receives the text.
    if crate::protocols::wgconf::looks_like_wg_quick(trimmed) {
        return ImportFormat::AmneziaWg;
    }
    if starts_with_ascii_case_insensitive(trimmed, "vpn://")
        || starts_with_ascii_case_insensitive(trimmed, "amnezia://")
    {
        return ImportFormat::Amnezia;
    }
    if URI_SCHEMES
        .iter()
        .any(|scheme| starts_with_ascii_case_insensitive(trimmed, scheme))
    {
        return ImportFormat::Uri;
    }

    // Happ metadata and Clash/Mihomo markers are cheap textual signatures seen in field imports.
    // Check these before general mixed-text extraction, but do not run a YAML parser here.
    if contains_ascii_case_insensitive(trimmed, "#profile-title:")
        || contains_ascii_case_insensitive(trimmed, "#subscription-userinfo:")
        || contains_ascii_case_insensitive(trimmed, "#support-url:")
        || contains_ascii_case_insensitive(trimmed, "#announcement:")
    {
        return ImportFormat::Happ;
    }
    if contains_ascii_case_insensitive(trimmed, "proxies:")
        || contains_ascii_case_insensitive(trimmed, "proxy-providers:")
    {
        return ImportFormat::ClashYaml;
    }

    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        if contains_ascii_case_insensitive(trimmed, "\"outbounds\"")
            && (contains_ascii_case_insensitive(trimmed, "\"type\"")
                || contains_ascii_case_insensitive(trimmed, "\"settings\""))
        {
            if contains_ascii_case_insensitive(trimmed, "\"streamsettings\"")
                || contains_ascii_case_insensitive(trimmed, "\"vnext\"")
            {
                return ImportFormat::XrayJson;
            }
            return ImportFormat::SingBoxJson;
        }
        return ImportFormat::NekoJson;
    }

    if trimmed.lines().any(|line| {
        let line = line.trim_start();
        URI_SCHEMES
            .iter()
            .any(|scheme| starts_with_ascii_case_insensitive(line, scheme))
    }) {
        return ImportFormat::Mixed;
    }
    ImportFormat::Base64
}

#[must_use]
pub(crate) fn starts_with_ascii_case_insensitive(value: &str, prefix: &str) -> bool {
    value
        .as_bytes()
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix.as_bytes()))
}

#[must_use]
pub(crate) fn contains_ascii_case_insensitive(value: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    value
        .as_bytes()
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_scheme_detection_is_ascii_case_insensitive() {
        assert_eq!(
            detect_format("  VLESS://id@example.com:443"),
            ImportFormat::Uri
        );
        assert_eq!(detect_format("HAPP://crypto/abc"), ImportFormat::Happ);
    }

    /// A `zapret://` link is a DPI-bypass strategy, not a proxy node, so the detector names it as
    /// its own format and the control layer can route it to the strategy pipeline (handbook §14.1).
    /// A `winws` command line is *not* classified here: a `.bat` needs its path or a marker probe,
    /// which is `zapret::detect_source`'s job.
    #[test]
    fn a_zapret_link_is_classified_as_a_strategy() {
        assert_eq!(detect_format("zapret://v1/AAAA"), ImportFormat::Zapret);
        assert_eq!(
            detect_format("  ZAPRET://v1/AAAA#general-alt11  "),
            ImportFormat::Zapret
        );
        // Not the scheme, and never a proxy link.
        assert_ne!(detect_format("zapret:/v1/AAAA"), ImportFormat::Zapret);
        assert_ne!(
            detect_format("vless://id@example.com:443"),
            ImportFormat::Zapret
        );
    }

    /// The detector names a `wg-quick`/`AmneziaWG` file by its structure, not by a path extension:
    /// the smart importer sees pasted text as well as files. A line list that merely mentions the
    /// section name is not a file.
    #[test]
    fn a_wg_quick_file_is_classified_by_its_structure() {
        let conf = "[Interface]\nPrivateKey = <placeholder>\nAddress = 172.16.0.2\n\
                    [Peer]\nPublicKey = key\n";
        assert_eq!(detect_format(conf), ImportFormat::AmneziaWg);
        assert_eq!(
            detect_format("# exported\n\n[Interface]\nPrivateKey = x\n"),
            ImportFormat::AmneziaWg,
            "comments and a missing [Peer] do not change what the file is"
        );
        assert_ne!(
            detect_format("[Interface]\nAddress = 172.16.0.2\n"),
            ImportFormat::AmneziaWg,
            "without a PrivateKey there is nothing to import"
        );
    }

    #[test]
    fn structured_markers_are_detected_without_full_parse() {
        assert_eq!(
            detect_format("proxies:\n  - name: test\n    type: ss"),
            ImportFormat::ClashYaml
        );
        assert_eq!(
            detect_format(r#"{"outbounds":[{"type":"vless"}]}"#),
            ImportFormat::SingBoxJson
        );
    }

    /// A scheme the parser supports must reach the parser. `AnyTLS` was implemented but not listed
    /// here, so a pasted link fell through to the Base64 path and was reported as garbage.
    #[test]
    fn anytls_and_named_refusals_are_uri_lines() {
        assert_eq!(
            detect_format("anytls://secret@example.com:443#Tokyo"),
            ImportFormat::Uri
        );
        assert_eq!(
            detect_format("ssr://MTE2LjE2Mi4xMjAuNTk6NTY2OnBsYWlu"),
            ImportFormat::Uri
        );
        assert_eq!(
            detect_format("tg://proxy?server=example.com&port=443&secret=x"),
            ImportFormat::Uri
        );
        // A list whose **first** line is a known scheme is `Uri`, not `Mixed` — however many lines
        // follow. `Mixed` is the shape whose first line is *not* a URI (a leading comment, a stray
        // header), and the line that decides it is then found by walking the lines. Both halves are
        // asserted, because a scheme added to `URI_SCHEMES` has to be found on either path: the
        // first line is read by one test, every other line by the other.
        assert_eq!(
            detect_format("vless://id@example.com:443#a\nanytls://p@example.com:443#b"),
            ImportFormat::Uri
        );
        assert_eq!(
            detect_format("# a subscription\nanytls://p@example.com:443#b"),
            ImportFormat::Mixed
        );
    }

    #[test]
    fn large_uri_list_stays_on_the_cheap_uri_path() {
        let line = "vless://00000000-0000-0000-0000-000000000001@example.com:443?security=tls#x\n";
        let input = line.repeat(4_000);
        assert_eq!(detect_format(&input), ImportFormat::Uri);
    }
}
