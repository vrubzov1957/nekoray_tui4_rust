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
//!   `Wg` node, rendered by Xray's WireGuard outbound plus its `finalmask` decoy.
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
                ServerSpec::Wg(WgWarpSpec {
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
mod tests;
