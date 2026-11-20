#![allow(clippy::doc_markdown)]

//! The smart importer's `wg-quick`/AmneziaWG branch.
//!
//! A `.conf` is a file like any other the importer accepts: the detector names it by its structure,
//! this module turns it into a draft and the ordinary preview/apply pipeline inserts it into the
//! selected group. The grammar itself is [`neko_domain::wgconf`] — the same one the WARP
//! acquisition path reads — so a profile and a re-import of its export cannot disagree.
//!
//! # Two node kinds, one file format
//!
//! `parse_wireguard` answers which kind the file is (`ADR-0209`):
//!
//! * Vanilla WireGuard — a `wireguard://`-shaped profile, WARP or any plain server — becomes a
//!   `Wgx` node, rendered by Xray's WireGuard outbound plus its `finalmask` decoy.
//! * AmneziaWG — any `S`/`H`/3.x parameter — becomes an `Awg` node, rendered by the
//!   `sing-box-lx` sidecar. Refusing it was correct until that engine existed; now the file is the
//!   one thing this product can carry without loss.
//!
//! The destination rule is the backend's (`neko-control::apply_import`): a preview that carries a
//! sidecar draft is refused when the selected group is the WARP group or a zapret group, so this
//! path never feeds the acquisition catalogue or the raw tier.

use crate::protocols::ParsedDraft;
use neko_domain::{
    Endpoint, ImportWarning, ServerSpec, SourceMeta, WARP_PEER_PUBLIC_KEY, WarpDecoy, WgWarpSpec,
    wgconf,
};

/// Parse a `.conf` into the one node this product can carry.
///
/// # Errors
///
/// The parser's own refusal, plus the two facts a node needs and a file can omit: an `Endpoint`
/// (this path does not invent a WARP pool address the way the acquisition flow may) and a tunnel
/// address. The message keeps the parser's words; the caller adds it to the preview's invalid list.
pub fn parse_amnezia_wg(text: &str, source: &SourceMeta) -> Result<ParsedDraft, String> {
    let name = name_from_source(source);
    let (spec, warnings) = match wgconf::parse_wireguard(text).map_err(format_error)? {
        wgconf::WgConf::Wireguard(import) => {
            let (host, port) = split_endpoint(import.endpoint.as_deref()).ok_or_else(|| {
                "the profile has no `Endpoint = host:port` line; add one, or acquire a profile from \
                 the WARP group where the endpoint pool is available"
                    .to_owned()
            })?;
            let mut warnings = import
                .notes
                .into_iter()
                .map(|message| ImportWarning {
                    code: "amnezia_wg_note".into(),
                    message,
                })
                .collect::<Vec<_>>();
            // A decoy-less **WARP** profile gets the measured recipe for the same reason acquisition
            // attaches one: Xray's WireGuard outbound without `finalmask` does not reach Cloudflare
            // on a blocked network. A plain WireGuard server named by its own peer key is left as the
            // file says — adding a recipe that server never asked for would be a different tunnel.
            let mut decoy = import.decoy;
            let is_warp = import.account.peer_public_key == WARP_PEER_PUBLIC_KEY;
            if is_warp && decoy.is_effectively_empty() {
                decoy = WarpDecoy::default_quic();
                warnings.push(ImportWarning {
                    code: "amnezia_wg_default_decoy".into(),
                    message: "the WARP profile carried no decoy chain or junk packets; the \
                              built-in QUIC recipe was attached so the tunnel has the masking its \
                              engine needs"
                        .into(),
                });
            }
            (
                ServerSpec::Wgx(WgWarpSpec {
                    tunnel: Endpoint { host, port },
                    account: import.account,
                    decoy,
                    source: source.clone(),
                }),
                warnings,
            )
        }
        // An AmneziaWG file needs no repair and no default recipe: the parser has already read every
        // field the engine takes, and the node is complete as the file wrote it (`ADR-0209`).
        wgconf::WgConf::Amnezia(import) => (
            ServerSpec::Awg(Box::new(import.into_spec(source.clone()))),
            Vec::new(),
        ),
    };
    let (draft, mut normalizer_warnings) = crate::normalize::finish_draft(&name, spec)?;
    let mut warnings = warnings;
    warnings.append(&mut normalizer_warnings);
    Ok(ParsedDraft { draft, warnings })
}

/// The parser's error in one line, with its detail. The preview's invalid entry is a sentence, and
/// losing the field the parser named would make the refusal unfixable from the interface.
fn format_error(error: neko_domain::PublicError) -> String {
    match error.detail {
        Some(detail) if !detail.trim().is_empty() => {
            format!("{}: {detail}", error.message)
        }
        _ => error.message,
    }
}

/// `host:port` from the file's `Endpoint` line.
///
/// The host may be a name or an address; an IPv6 literal may be bracketed the way `wg-quick` writes
/// it. A missing port is not guessed: the node needs a dialable endpoint, and `0` would only turn the
/// mistake into a timeout.
///
/// Delegates to [`wgconf::split_endpoint`], which the AWG branch uses too: a second splitter is how
/// the two paths would come to disagree about `[2606:4700::1]:2408` (`ADR-0209`).
fn split_endpoint(raw: Option<&str>) -> Option<(String, u16)> {
    wgconf::split_endpoint(raw?)
}

/// The node's name: the file stem when the source names a file, otherwise the format's name.
fn name_from_source(source: &SourceMeta) -> String {
    source
        .source_name
        .as_deref()
        .map(std::path::Path::new)
        .and_then(std::path::Path::file_stem)
        .map(|stem| stem.to_string_lossy().trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "AmneziaWG".to_owned())
}

/// Whether the text is a `wg-quick` file: an `[Interface]` section with a `PrivateKey`.
///
/// Structural rather than extension-based, because the importer sees pasted text and files alike and
/// a path's extension is not a fact about its contents. Leading comments, blank lines and the full
/// `[Peer]` section are allowed; only the two facts that make the file parseable are required.
#[must_use]
pub fn looks_like_wg_quick(text: &str) -> bool {
    let mut interface = false;
    let mut private_key = false;
    for line in text.lines().take(64) {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.eq_ignore_ascii_case("[Interface]") {
            interface = true;
            continue;
        }
        if interface
            && let Some((key, _)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("PrivateKey")
        {
            private_key = true;
        }
        if private_key && line.eq_ignore_ascii_case("[Peer]") {
            return true;
        }
    }
    interface && private_key
}

#[cfg(test)]
mod tests {
    use super::*;
    use neko_domain::{ImportFormat, SourceKind, SourceMeta};

    fn source(name: Option<&str>) -> SourceMeta {
        SourceMeta {
            source_kind: SourceKind::File,
            source_name: name.map(ToOwned::to_owned),
            imported_at_ms: 0,
            original_format: ImportFormat::AmneziaWg,
        }
    }

    /// A real WARP `.conf` shape, with a placeholder key: no live key enters the repository.
    const CONF: &str = "\
[Interface]
PrivateKey = <placeholder-not-a-real-key>
Address = 10.99.0.2, fd00:1234:5678:9abc::2
DNS = 1.1.1.1, 1.0.0.1
MTU = 1280
S1 = 0
S2 = 0
S3 = 0
S4 = 0
Jc = 4
Jmin = 40
Jmax = 70
H1 = 1
H2 = 2
H3 = 3
H4 = 4
I1 = <b 0xc0ffee00a1b2c3d4e5f60718293a4b5c>

[Peer]
PublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 198.51.100.7:51820
";

    #[test]
    fn a_conf_becomes_a_wgx_draft_with_its_tunnel_and_decoy() {
        let parsed = parse_amnezia_wg(CONF, &source(Some("sample-awg.conf"))).expect("a WARP conf");
        assert_eq!(parsed.draft.name, "sample-awg");
        let ServerSpec::Wgx(node) = &parsed.draft.spec else {
            panic!("a `.conf` is a WGx node");
        };
        assert_eq!(node.tunnel.host, "198.51.100.7");
        assert_eq!(node.tunnel.port, 51820);
        assert_eq!(node.account.address_v4, "10.99.0.2");
        assert_eq!(node.account.peer_public_key, WARP_PEER_PUBLIC_KEY);
        assert_eq!(node.decoy.jc, 4);
        assert_eq!(node.decoy.jmin, 40);
        assert_eq!(node.decoy.jmax, 70);
        assert!(!node.decoy.is_effectively_empty());
        assert_eq!(node.source.original_format, ImportFormat::AmneziaWg);
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
    }

    /// A destination name is a label, not the format: a clipboard paste has none and still gets a
    /// name a user can find in the table.
    #[test]
    fn a_nameless_source_gets_the_format_name() {
        let parsed = parse_amnezia_wg(CONF, &source(None)).expect("parse");
        assert_eq!(parsed.draft.name, "AmneziaWG");
    }

    /// A file with no endpoint is refused rather than pointed at a guessed pool address: this path
    /// has no acquisition context to draw one from, and a silent substitution is a different tunnel.
    #[test]
    fn a_missing_endpoint_is_refused() {
        let text = CONF.replace("Endpoint = 198.51.100.7:51820", "Endpoint = ");
        let error = parse_amnezia_wg(&text, &source(None)).expect_err("no endpoint");
        assert!(error.contains("Endpoint"), "{error}");
    }

    /// A decoy-less profile is importable but gets the measured recipe and says so.
    #[test]
    fn a_profile_without_a_decoy_gets_the_built_in_recipe_and_a_warning() {
        let text = CONF
            .lines()
            .filter(|line| {
                let line = line.trim();
                !line.starts_with("Jc")
                    && !line.starts_with("Jmin")
                    && !line.starts_with("Jmax")
                    && !line.starts_with("I1")
            })
            .collect::<Vec<_>>()
            .join("\n");
        let parsed = parse_amnezia_wg(&text, &source(None)).expect("parse");
        let ServerSpec::Wgx(node) = &parsed.draft.spec else {
            panic!("WGx");
        };
        assert!(!node.decoy.is_effectively_empty());
        assert!(parsed.warnings.iter().any(|warning| {
            warning.code == "amnezia_wg_default_decoy" && warning.message.contains("built-in QUIC")
        }));
    }

    /// A plain WireGuard server with no decoy stays without one: the built-in WARP recipe is a
    /// Cloudflare-shaped tunnel, and attaching it to a server that never asked for masking would be
    /// a different connection.
    #[test]
    fn a_plain_wireguard_profile_without_a_decoy_keeps_it_empty() {
        let text = CONF
            .replace(
                WARP_PEER_PUBLIC_KEY,
                "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            )
            .lines()
            .filter(|line| {
                let line = line.trim();
                !line.starts_with("Jc")
                    && !line.starts_with("Jmin")
                    && !line.starts_with("Jmax")
                    && !line.starts_with("I1")
            })
            .collect::<Vec<_>>()
            .join("\n");
        let parsed = parse_amnezia_wg(&text, &source(None)).expect("parse");
        let ServerSpec::Wgx(node) = &parsed.draft.spec else {
            panic!("WGx");
        };
        assert!(node.decoy.is_effectively_empty());
        assert!(
            !parsed
                .warnings
                .iter()
                .any(|warning| warning.code == "amnezia_wg_default_decoy")
        );
    }

    /// A plain WireGuard server (any peer key, no `S`/`H`) is the same node a `wireguard://` link
    /// already makes. Only the WARP acquisition path insists on Cloudflare's peer.
    #[test]
    fn a_plain_wireguard_peer_is_accepted_without_the_warp_peer_key() {
        let text = CONF.replace(
            WARP_PEER_PUBLIC_KEY,
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        );
        let parsed = parse_amnezia_wg(&text, &source(None)).expect("a plain WireGuard profile");
        let ServerSpec::Wgx(node) = &parsed.draft.spec else {
            panic!("WGx");
        };
        assert_eq!(
            node.account.peer_public_key,
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="
        );
    }

    /// The shape AmneziaWG 3.x exports: `S ≠ 0`, a header key, padding and timing ranges. It is one
    /// node — an `Awg` — and every value survives into the spec, because the engine (not the parser)
    /// is what acts on them (`ADR-0209`). Values are placeholders; no live key enters the repository.
    const AWG_CONF: &str = "\
[Interface]
Address = 10.8.1.7/32
DNS = 8.8.8.8, 9.9.9.9
PrivateKey = <placeholder-not-a-real-key>
Jc = 6
Jmin = 10
Jmax = 50
S1 = 105
S2 = 23
S3 = 40
S4 = 12
H1 = 1
H2 = 2
H3 = 3
H4 = 4
HeaderProtectionKey = <placeholder-header-key>
ContentPaddingAddition = 10-100
RekeyAfterTime = 100-120
RekeyTimeout = 3-7
RejectAfterTime = 150-180
KeepaliveTimeout = 5-15
MaxHandshakeAttempts = 15-20
RandomTrailers = on
DisableCookies = on

[Peer]
PublicKey = AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyA=
PresharedKey = <placeholder-preshared-key>
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 198.51.100.9:37330
PersistentKeepalive = 25-35
";

    /// A profile for a real AmneziaWG server becomes an `Awg` node rather than a refusal: the engine
    /// that speaks it is the `sing-box-lx` sidecar (`ADR-0209`).
    #[test]
    fn an_awg_server_profile_becomes_an_awg_node() {
        let parsed =
            parse_amnezia_wg(AWG_CONF, &source(Some("amnezia.conf"))).expect("an AWG conf");
        let ServerSpec::Awg(node) = &parsed.draft.spec else {
            panic!("an AWG profile is an Awg node");
        };
        assert_eq!(node.tunnel.host, "198.51.100.9");
        assert_eq!(node.tunnel.port, 37330);
        assert_eq!(node.account.address_v4, "10.8.1.7");
        assert_eq!(node.account.mtu, neko_domain::DEFAULT_WG_MTU);
        assert_eq!(node.obfuscation.jc, Some(6));
        assert_eq!(node.obfuscation.s4, Some(12));
        assert_eq!(
            node.obfuscation
                .h1
                .as_ref()
                .map(neko_domain::WgRange::as_str),
            Some("1")
        );
        assert!(node.obfuscation.header_protection_key.is_some());
        assert_eq!(
            node.obfuscation
                .content_padding_addition
                .as_ref()
                .map(neko_domain::WgRange::as_str),
            Some("10-100")
        );
        assert_eq!(node.obfuscation.random_trailers, Some(true));
        assert_eq!(node.obfuscation.disable_cookies, Some(true));
        assert_eq!(
            node.keepalive.as_ref().map(neko_domain::WgRange::as_str),
            Some("25-35")
        );
        assert_eq!(node.allowed_ips, vec!["0.0.0.0/0", "::/0"]);
        assert_eq!(node.source.original_format, ImportFormat::AmneziaWg);
        assert_eq!(parsed.draft.name, "amnezia");
    }

    /// A name is not dialable before the tunnel exists, so an AWG endpoint must be an address. The
    /// refusal names the reason rather than letting every connect time out (`ADR-0209`).
    #[test]
    fn an_awg_endpoint_that_is_a_name_is_refused_by_name() {
        let text = AWG_CONF.replace(
            "Endpoint = 198.51.100.9:37330",
            "Endpoint = awg.example.com:37330",
        );
        let error = parse_amnezia_wg(&text, &source(None)).expect_err("not an address");
        assert!(error.contains("literal address"), "{error}");
    }

    /// A 3.x field alone is enough to classify the file, even with `S = 0`: the engine that renders
    /// padding and header protection is the same one that renders `S` (`ADR-0209`).
    #[test]
    fn a_three_x_field_alone_makes_the_file_an_awg_node() {
        let text = CONF.replace(
            "I1 = <b 0xc0ffee00a1b2c3d4e5f60718293a4b5c>",
            "RandomTrailers = on",
        );
        let parsed = parse_amnezia_wg(&text, &source(None)).expect("a 3.x profile");
        assert!(matches!(parsed.draft.spec, ServerSpec::Awg(_)));
    }

    #[test]
    fn structural_detection_needs_an_interface_and_a_private_key() {
        assert!(looks_like_wg_quick(CONF));
        assert!(looks_like_wg_quick(
            "# a comment\n\n[Interface]\nPrivateKey = x\n[Peer]\nPublicKey = y\n"
        ));
        assert!(!looks_like_wg_quick("[Interface]\nAddress = 10.99.0.2\n"));
        assert!(!looks_like_wg_quick(
            "vless://id@example.com:443#name\nvless://other@example.com:443"
        ));
    }

    #[test]
    fn split_endpoint_keeps_names_addresses_and_bracketed_v6() {
        assert_eq!(
            split_endpoint(Some("198.51.100.7:51820")),
            Some(("198.51.100.7".into(), 51820))
        );
        assert_eq!(
            split_endpoint(Some("engage.example.com:500")),
            Some(("engage.example.com".into(), 500))
        );
        assert_eq!(
            split_endpoint(Some("[2606:4700::1]:2408")),
            Some(("2606:4700::1".into(), 2408))
        );
        assert_eq!(split_endpoint(Some("host")), None);
        assert_eq!(split_endpoint(Some("host:0")), None);
    }
}
