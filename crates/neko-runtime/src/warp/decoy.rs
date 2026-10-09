//! The decoy compiler: an AmneziaWG `I1…I5` chain becomes Xray `finalmask.udp[noise]` entries.
//!
//! # Why this exists at all, and why it is measured rather than reasoned about
//!
//! A plain WireGuard handshake is trivially identifiable, and on the network this was built for it is
//! dropped: measured, a profile rendered **without** masking answered nothing at all on 8 of 8, 6 of
//! 6, 6 of 6 and 3 of 3 attempts, every failure hanging for the full probe budget rather than being
//! slow (iteration 35, `warp-w0-findings.md` §12). The same profile **with** its own chain answered
//! `warp=on` in 0.2–0.4 s every time. So the decoy is not a hardening nicety here; it is the
//! difference between a tunnel and no tunnel.
//!
//! # The chain's grammar
//!
//! AmneziaWG's `I1…I5` are *chains*, not blobs: each line is a sequence of `<…>` tokens that are
//! concatenated into the packet sent before the handshake. The tokens seen in the corpus this was
//! built against (`tmp/warp_configs/*.conf`, 6 profiles) are:
//!
//! * `<b 0x…>` — literal bytes. The only form in that corpus, 245 B to 1250 B.
//! * `<r N>` — `N` random bytes.
//!
//! AmneziaWG's own documentation also names `<t>` and `<c>` (a timestamp and a counter). **They are
//! refused rather than approximated**, because Xray's `noise` has no way to express them: a chain
//! rendered with those parts silently missing is a decoy that does not match what the profile's
//! author sent, and this subsystem's whole job is to be faithful about what it can and cannot do.
//!
//! # The junk, and why both halves are kept
//!
//! After the chain, `Jc` packets of `rand(Jmin..=Jmax)` bytes are sent. Measured in isolation, neither
//! half is enough: a 1200-byte chain **alone** answered 0 of 6, four random packets **alone**
//! answered 0 of 6, and the two together answered 6 of 6. So [`noise_entries`] emits the
//! chain followed by the junk, in the order the working configurations use, and nothing here
//! "optimises" the recipe — an edit to this function is an edit to a measured recipe.

use base64::Engine as _;
use serde_json::{Value, json};

/// The delay Xray puts before the literal chain packet.
///
/// Copied from the generator's own Xray output (`tmp/warp_configs/XrayWARP_11.json`), not chosen:
/// the delays are part of the recipe the working configuration uses.
const CHAIN_DELAY: &str = "1-2";

/// The delay before each junk packet, likewise taken from the working configuration.
const JUNK_DELAY: &str = "1-3";

// ── the recipe's data lives in the domain, and this module renders it ─────────────────────────────
//
// `WarpDecoy` and `DecoyPart` are **the domain's types** (`ADR-0117`, working doc §3 B1). They were
// duplicated here for one iteration while the two crates were being moved onto the self-contained
// spec, and the duplication is now gone: the recipe is part of a node's `spec_json`, so the type that
// describes it belongs with the other persisted vocabulary, and a second copy would be a second place
// for a `Jc` default to drift — which on this network is the difference between a tunnel and no
// tunnel.
//
// What stays here is the half that is genuinely the **engine's**: [`NoiseEntry`] and its `to_xray`,
// which encode Xray's `finalmask.udp[noise]` schema. That schema is not the domain's business, and
// keeping it here is what makes a change to it touch one file.
pub use neko_domain::{
    DEFAULT_JC, DEFAULT_JMAX, DEFAULT_JMIN, DEFAULT_QUIC_CHAIN, DecoyPart, WarpDecoy,
};

/// One entry of the rendered `noise` array.
///
/// A neutral type rather than the JSON: the compiler's contract is "these bytes, in this order", and
/// keeping the JSON shape in the renderer means a change to Xray's schema touches one file instead of
/// two. [`Self::to_xray`] is that one place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoiseEntry {
    /// A literal packet.
    Packet(Vec<u8>),
    /// `min..=max` random bytes, redrawn per connection.
    Rand { min: u16, max: u16 },
}

impl NoiseEntry {
    /// The Xray `finalmask.udp[noise]` element for this entry.
    ///
    /// **`packet` is base64, not hex.** Measured on the pin: `{"packet":"c700…"}` is refused with
    /// `illegal base64 data at input byte 184`, while the base64 of the same bytes validates and
    /// tunnels. The handbook and the supplement both draw this field as hex; both are wrong, and
    /// `ADR-0102` records the correction.
    #[must_use]
    pub fn to_xray(&self) -> Value {
        match self {
            Self::Packet(bytes) => json!({
                "packet": base64::engine::general_purpose::STANDARD.encode(bytes),
                "delay": CHAIN_DELAY,
            }),
            Self::Rand { min, max } => json!({
                "rand": format!("{min}-{max}"),
                "delay": JUNK_DELAY,
            }),
        }
    }
}

/// Every entry the renderer emits, in order: the chain, then `Jc` junk packets.
///
/// A free function rather than a method, and the orphan rule is the reason: `WarpDecoy` belongs to
/// `neko-domain`, and an inherent `impl` may only be written in the crate that defines the type. The
/// body is the one the method had — this is a move, not a rewrite.
///
/// The order is the measured one (see the module docs). `jmin > jmax` is normalised rather than
/// refused, because the pair comes from a third-party file and swapping two numbers is a faithful
/// rendering of "somewhere between these", while a refusal would reject a profile whose only defect
/// is a typo the engine itself tolerates.
#[must_use]
pub fn noise_entries(decoy: &WarpDecoy) -> Vec<NoiseEntry> {
    let mut entries: Vec<NoiseEntry> = decoy
        .chain
        .iter()
        .map(|part| match part {
            DecoyPart::Bytes(bytes) => NoiseEntry::Packet(bytes.clone()),
            DecoyPart::Random(count) => NoiseEntry::Rand {
                min: *count,
                max: *count,
            },
        })
        .collect();
    let (min, max) = (decoy.jmin.min(decoy.jmax), decoy.jmin.max(decoy.jmax));
    for _ in 0..decoy.jc {
        entries.push(NoiseEntry::Rand { min, max });
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use neko_domain::ErrorCode;

    /// The 93-byte decoy the generator's own Xray config carries. This is the golden for "the bytes
    /// survive the trip", and the vector the base64 correction was measured against.
    const QUIC_DECOY: &str = "c70000000101ee00004052dce5fd8b7962ba5c6a03d50565ac10d5cf625b0504d3dd5fc9d3e1e620bb4fd278dd951bb491a144244d01fd9decd226554690447e87773fb6e5212d09e8a5aa2cd9a2a3e25325b5b81264b0a2c315594e05";

    #[test]
    fn a_byte_token_becomes_its_bytes_and_not_its_text() {
        let parts = WarpDecoy::parse_chain(&format!("<b 0x{QUIC_DECOY}>")).expect("parse");
        assert_eq!(parts.len(), 1);
        let DecoyPart::Bytes(bytes) = &parts[0] else {
            panic!("expected bytes, got {:?}", parts[0]);
        };
        assert_eq!(bytes.len(), 93, "hex pairs, not characters");
        assert_eq!(bytes[0], 0xc7);
        assert_eq!(bytes[4], 0x01);
    }

    /// The correction `ADR-0102` records: the wire field is base64. If this test ever passes with a
    /// hex string, the pin has changed and the renderer must be re-measured.
    #[test]
    fn the_rendered_packet_is_base64_of_the_bytes_and_never_hex() {
        let parts = WarpDecoy::parse_chain(&format!("<b 0x{QUIC_DECOY}>")).expect("parse");
        let decoy = WarpDecoy::from_parts(parts, 0, 0, 0);
        let entry = &noise_entries(&decoy)[0];
        let value = entry.to_xray();
        let packet = value["packet"].as_str().expect("a string");
        assert_eq!(
            packet,
            base64::engine::general_purpose::STANDARD.encode(
                (0..QUIC_DECOY.len() / 2)
                    .map(|i| u8::from_str_radix(&QUIC_DECOY[i * 2..i * 2 + 2], 16).expect("hex"))
                    .collect::<Vec<u8>>()
            ),
            "the packet is the base64 of the bytes"
        );
        assert!(!packet.contains(QUIC_DECOY), "and it is not the hex text");
        assert!(!value["packet"].as_str().expect("s").starts_with("c700"));
    }

    /// The measured recipe: chain first, then exactly `Jc` junk packets of the declared range. The
    /// order and the counts are a golden because both halves were measured to be load-bearing.
    #[test]
    fn the_recipe_is_the_chain_followed_by_exactly_jc_junk_packets() {
        let parts = WarpDecoy::parse_chain(&format!("<b 0x{QUIC_DECOY}>")).expect("parse");
        let decoy = WarpDecoy::from_parts(parts, 4, 40, 70);
        let entries = noise_entries(&decoy);
        assert_eq!(entries.len(), 5, "one chain packet plus four junk");
        assert!(matches!(entries[0], NoiseEntry::Packet(_)));
        for entry in &entries[1..] {
            assert_eq!(
                *entry,
                NoiseEntry::Rand { min: 40, max: 70 },
                "every junk packet carries the declared range"
            );
        }
        assert_eq!(decoy.label(), "quic");
        assert!(!decoy.is_effectively_empty());
    }

    /// Two `I` lines are two packets, in the order the profile declares them (`WARPm3_49`).
    #[test]
    fn two_i_lines_are_two_packets_in_declaration_order() {
        let first = WarpDecoy::parse_chain("<b 0x494e5649544520>").expect("I1");
        let second = WarpDecoy::parse_chain("<b 0x5349502f322e30>").expect("I2");
        let mut chain = first;
        chain.extend(second);
        let decoy = WarpDecoy::from_parts(chain, 1, 40, 70);
        let entries = noise_entries(&decoy);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0], NoiseEntry::Packet(b"INVITE ".to_vec()));
        assert_eq!(entries[1], NoiseEntry::Packet(b"SIP/2.0".to_vec()));
        assert_eq!(decoy.label(), "sip");
    }

    #[test]
    fn a_random_token_is_a_count_and_not_a_packet() {
        let parts = WarpDecoy::parse_chain("<r 16><b 0x00ff>").expect("parse");
        assert_eq!(
            parts,
            vec![DecoyPart::Random(16), DecoyPart::Bytes(vec![0, 0xff])]
        );
        assert_eq!(
            parts[0],
            DecoyPart::Random(16),
            "`<r N>` is N bytes drawn at connect time"
        );
    }

    /// The honest refusal: a token this build cannot render is named, rather than silently dropped
    /// into a chain that would send a different decoy than the profile describes.
    #[test]
    fn a_token_with_no_xray_equivalent_is_refused_and_named() {
        let error = WarpDecoy::parse_chain("<t>").expect_err("<t> has no noise equivalent");
        assert_eq!(error.code, ErrorCode::ParseFailed);
        assert!(
            error.message.contains("<t>"),
            "the message names the token: {}",
            error.message
        );
        assert!(
            error
                .detail
                .as_deref()
                .unwrap_or_default()
                .contains("finalmask"),
            "and says why"
        );
    }

    #[test]
    fn malformed_chains_are_refused_with_the_reason() {
        // The wording follows the **domain's** parser, which is the one that survived the collapse
        // (`ADR-0117`, working doc §3 B1). The needles are the load-bearing half of each message —
        // what a user has to be able to read to fix the file — rather than the full sentence, so a
        // later edit that rephrases without losing the reason does not fail this test.
        for (input, needle) in [
            ("<b 0xzz>", "not a hex digit"),
            ("<b 0xabc>", "odd number of hex digits"),
            ("<b 0x>", "no bytes"),
            ("<r x>", "not a count"),
            ("<b 0x00", "unclosed"),
            ("junk<b 0x00>", "outside its tokens"),
        ] {
            let error = WarpDecoy::parse_chain(input).expect_err(input);
            assert_eq!(error.code, ErrorCode::ParseFailed, "{input}");
            let text = format!("{} {}", error.message, error.detail.unwrap_or_default());
            assert!(text.contains(needle), "{input}: {text:?} lacks {needle:?}");
        }
    }

    /// An empty chain with no junk is the state the renderer must refuse: measured, an empty `noise`
    /// array tunnels no better than no `finalmask` at all.
    #[test]
    fn an_empty_decoy_reports_itself_as_effectively_empty() {
        assert!(WarpDecoy::none().is_effectively_empty());
        assert_eq!(WarpDecoy::none().label(), "none");
        assert!(noise_entries(&WarpDecoy::none()).is_empty());
        // Junk alone is *not* empty — it is a decoy, just a weak one.
        assert!(!WarpDecoy::from_parts(Vec::new(), 4, 40, 70).is_effectively_empty());
        assert_eq!(
            WarpDecoy::from_parts(Vec::new(), 4, 40, 70).label(),
            "custom"
        );
    }

    /// `Jmin > Jmax` is normalised, not refused: it is a third-party file's typo, and the range is
    /// still what the file means.
    #[test]
    fn a_reversed_junk_range_is_normalised_rather_than_refused() {
        let decoy = WarpDecoy::from_parts(Vec::new(), 1, 70, 40);
        assert_eq!(
            noise_entries(&decoy),
            vec![NoiseEntry::Rand { min: 40, max: 70 }]
        );
    }

    /// The chain length is what `doctor` prints and what a "suspiciously short decoy" warning would
    /// be built on, so it is the minimum contribution and not a guess.
    #[test]
    fn the_chain_length_counts_random_tokens_as_their_minimum() {
        let parts = WarpDecoy::parse_chain("<b 0x00ff><r 8>").expect("parse");
        let decoy = WarpDecoy::from_parts(parts, 0, 0, 0);
        assert_eq!(decoy.chain_len(), 2 + 8);
    }
}
