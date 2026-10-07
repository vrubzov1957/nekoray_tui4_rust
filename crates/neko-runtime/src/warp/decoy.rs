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
//! answered 0 of 6, and the two together answered 6 of 6. So [`WarpDecoy::noise_entries`] emits the
//! chain followed by the junk, in the order the working configurations use, and nothing here
//! "optimises" the recipe — an edit to this function is an edit to a measured recipe.

use base64::Engine as _;
use neko_domain::{ErrorCode, PublicError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The delay Xray puts before the literal chain packet.
///
/// Copied from the generator's own Xray output (`tmp/warp_configs/XrayWARP_11.json`), not chosen:
/// the delays are part of the recipe the working configuration uses.
const CHAIN_DELAY: &str = "1-2";

/// The delay before each junk packet, likewise taken from the working configuration.
const JUNK_DELAY: &str = "1-3";

/// One part of a chain, before it becomes bytes.
///
/// `Serialize`/`Deserialize` because a profile's decoy is part of what is written to the profile's
/// own `0600` secrets file: the recipe is a property of the profile (`ADR-0089`'s rule applied to
/// WARP), so it has to survive a restart. The representation is externally tagged — `{"bytes":[…]}`
/// and `{"random":N}` — because internally-tagged serde flattens *struct* variants only and a
/// newtype over a primitive fails at serialization while an in-process test never reaches it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecoyPart {
    /// `<b 0x…>` — literal bytes.
    Bytes(Vec<u8>),
    /// `<r N>` — `N` bytes drawn at connect time.
    Random(u16),
}

impl DecoyPart {
    /// How many bytes this part contributes at minimum, for the "is this chain plausible" check.
    #[must_use]
    fn min_len(&self) -> usize {
        match self {
            Self::Bytes(bytes) => bytes.len(),
            Self::Random(count) => usize::from(*count),
        }
    }
}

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

/// A profile's decoy: the `I` chain plus the junk parameters.
///
/// `Serialize`/`Deserialize` for the same reason as [`DecoyPart`]: the recipe is part of the profile,
/// and a profile that forgot its recipe after a restart is the 0-of-6 case measured in iteration 35.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WarpDecoy {
    /// The chain parts, in the order the profile declares them (`I1`, then `I2`, …).
    pub chain: Vec<DecoyPart>,
    /// `Jc` — how many junk packets follow the chain.
    pub jc: u16,
    /// `Jmin`/`Jmax` — the junk size range, inclusive.
    pub jmin: u16,
    pub jmax: u16,
}

/// The built-in QUIC-masquerade `I1` chain, as hex, for a profile this product generates.
///
/// The bytes are the long-header QUIC Initial from the `XrayWARP_11.json` that measured 8 of 8 on the
/// blocked egress (iteration 35, `warp-w0-findings.md` §12). A generated profile needs *some* chain —
/// measured, one without tunnels as badly as one with no `finalmask` at all, and the recipe is the
/// carrier rather than an optimisation — so the default is a measured one rather than a constructed
/// guess. A profile may replace it with an imported or custom chain; only the *default* is fixed.
pub const DEFAULT_QUIC_CHAIN: &str = "c70000000101ee00004052dce5fd8b7962ba5c6a03d50565ac10d5cf625b0504d3dd5fc9d3e1e620bb4fd278dd951bb491a144244d01fd9decd226554690447e87773fb6e5212d09e8a5aa2cd9a2a3e25325b5b81264b0a2c315594e05";

/// The junk count and range every generated profile starts with: `Jc × rand(40–70)`, the pair measured
/// alongside the chain (iteration 35, §12). Isolated from the chain because the two are one recipe and
/// the measurement is that neither half works reliably alone.
pub const DEFAULT_JC: u16 = 4;
pub const DEFAULT_JMIN: u16 = 40;
pub const DEFAULT_JMAX: u16 = 70;

impl WarpDecoy {
    /// A profile with no decoy at all.
    #[must_use]
    pub fn none() -> Self {
        Self::default()
    }

    /// The built-in QUIC-masquerade recipe a generated profile starts with.
    ///
    /// Falls back to [`Self::none`] only if the constant above stopped parsing, which a test pins; the
    /// fallback is written out rather than an `expect` so a corrupted constant cannot panic a launcher.
    #[must_use]
    pub fn default_quic() -> Self {
        match Self::parse_chain(&format!("<b 0x{DEFAULT_QUIC_CHAIN}>")) {
            Ok(chain) => Self::from_parts(chain, DEFAULT_JC, DEFAULT_JMIN, DEFAULT_JMAX),
            Err(_) => Self::none(),
        }
    }

    /// Whether this decoy would render an empty `noise` array — which is **not** the same as "no
    /// decoy": measured, an empty `noise` list tunnels exactly as badly as no `finalmask` at all
    /// (0 of 8 both ways). The renderer treats this as a refusal rather than as a silent no-op.
    #[must_use]
    pub fn is_effectively_empty(&self) -> bool {
        self.chain.is_empty() && self.jc == 0
    }

    /// Total minimum bytes the chain contributes, for `doctor` and for the label heuristic.
    #[must_use]
    pub fn chain_len(&self) -> usize {
        self.chain.iter().map(DecoyPart::min_len).sum()
    }

    /// Parse one `I<n>` line into its parts.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::ParseFailed`] on an unknown token, on a token that is not closed, or on hex that
    /// is not hex. Every one of those names the token in `detail`: a chain that renders short is a
    /// profile that silently fails to tunnel, which is far more expensive to diagnose than a refusal
    /// at import time.
    pub fn parse_chain(line: &str) -> Result<Vec<DecoyPart>, PublicError> {
        let mut parts = Vec::new();
        let mut rest = line.trim();
        while !rest.is_empty() {
            let Some(open) = rest.find('<') else {
                // Text between tokens is not part of AmneziaWG's grammar; a chain that carries any
                // is one this compiler does not understand, and guessing would be a silent shortfall.
                return Err(PublicError::new(
                    ErrorCode::ParseFailed,
                    "the decoy chain carries text outside its tokens",
                )
                .detail(format!("unexpected {:?}", truncate(rest))));
            };
            if open != 0 {
                return Err(PublicError::new(
                    ErrorCode::ParseFailed,
                    "the decoy chain carries text outside its tokens",
                )
                .detail(format!("unexpected {:?}", truncate(&rest[..open]))));
            }
            let after = &rest[open + 1..];
            let Some(close) = after.find('>') else {
                return Err(PublicError::new(
                    ErrorCode::ParseFailed,
                    "the decoy chain has an unclosed token",
                )
                .detail(format!("starts {:?}", truncate(&rest[open..]))));
            };
            let token = &after[..close];
            let (kind, argument) = match token.split_once(' ') {
                Some((kind, argument)) => (kind, argument.trim()),
                None => (token, ""),
            };
            match kind {
                "b" => {
                    let hex = argument
                        .strip_prefix("0x")
                        .or_else(|| argument.strip_prefix("0X"))
                        .unwrap_or(argument);
                    let bytes = decode_hex(hex).map_err(|reason| {
                        PublicError::new(
                            ErrorCode::ParseFailed,
                            "the decoy chain has a byte token that is not hex",
                        )
                        .detail(format!("<b …>: {reason}"))
                    })?;
                    if bytes.is_empty() {
                        return Err(PublicError::new(
                            ErrorCode::ParseFailed,
                            "the decoy chain has an empty byte token",
                        )
                        .detail("<b 0x> carries no bytes".to_owned()));
                    }
                    parts.push(DecoyPart::Bytes(bytes));
                }
                "r" => {
                    let count: u16 = argument.parse().map_err(|_| {
                        PublicError::new(
                            ErrorCode::ParseFailed,
                            "the decoy chain has a random token that is not a count",
                        )
                        .detail(format!("<r {argument}>"))
                    })?;
                    parts.push(DecoyPart::Random(count));
                }
                other => {
                    return Err(PublicError::new(
                        ErrorCode::ParseFailed,
                        format!("the decoy chain uses a token this build cannot render: <{other}>"),
                    )
                    .detail(
                        "AmneziaWG's `<t>` (timestamp) and `<c>` (counter) have no equivalent in \
                         Xray's `finalmask` noise, and rendering the chain without them would send \
                         a decoy that is not the one this profile describes",
                    ));
                }
            }
            rest = after[close + 1..].trim_start();
        }
        Ok(parts)
    }

    /// Build a decoy from an already-parsed chain and the junk parameters.
    #[must_use]
    pub fn from_parts(chain: Vec<DecoyPart>, jc: u16, jmin: u16, jmax: u16) -> Self {
        Self {
            chain,
            jc,
            jmin,
            jmax,
        }
    }

    /// Every entry the renderer emits, in order: the chain, then `Jc` junk packets.
    ///
    /// The order is the measured one — see the module docs. `jmin > jmax` is normalised rather than
    /// refused, because the pair comes from a third-party file and swapping two numbers is a
    /// faithful rendering of "somewhere between these", while a refusal would reject a profile whose
    /// only defect is a typo the engine itself tolerates.
    #[must_use]
    pub fn noise_entries(&self) -> Vec<NoiseEntry> {
        let mut entries: Vec<NoiseEntry> = self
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
        let (min, max) = (self.jmin.min(self.jmax), self.jmin.max(self.jmax));
        for _ in 0..self.jc {
            entries.push(NoiseEntry::Rand { min, max });
        }
        entries
    }

    /// A short label for the UI and for `warp_profiles.decoy_ref` — never the bytes.
    ///
    /// Three shapes are recognised because they are the three the corpus and the generator produce: a
    /// QUIC Initial (a long-header first byte with version 1), a SIP request (`INVITE `, the
    /// `WARPm3_49` mask), and everything else. The label is a **hint for a human**, not a classifier
    /// anything branches on.
    #[must_use]
    pub fn label(&self) -> &'static str {
        if self.is_effectively_empty() {
            return "none";
        }
        match self.chain.first() {
            Some(DecoyPart::Bytes(bytes)) if looks_like_quic_initial(bytes) => "quic",
            Some(DecoyPart::Bytes(bytes))
                if bytes.starts_with(b"INVITE ") || bytes.starts_with(b"SIP/") =>
            {
                "sip"
            }
            _ => "custom",
        }
    }
}

/// Whether `bytes` opens the way a QUIC Initial does: the long-header form bit, the fixed bit, and
/// version 1.
///
/// A three-bit test rather than a parse — this decides a display label, and a stricter test would
/// only turn a label into a refusal.
fn looks_like_quic_initial(bytes: &[u8]) -> bool {
    bytes.len() >= 5 && bytes[0] & 0x80 != 0 && bytes[0] & 0x40 != 0 && bytes[1..5] == [0, 0, 0, 1]
}

/// Decode a hex string, with the reason on failure.
fn decode_hex(text: &str) -> Result<Vec<u8>, String> {
    if text.len() % 2 != 0 {
        return Err(format!("{} hex digits is an odd count", text.len()));
    }
    let mut out = Vec::with_capacity(text.len() / 2);
    let bytes = text.as_bytes();
    for pair in bytes.chunks(2) {
        let hi = (pair[0] as char)
            .to_digit(16)
            .ok_or_else(|| format!("{:?} is not a hex digit", pair[0] as char))?;
        let lo = (pair[1] as char)
            .to_digit(16)
            .ok_or_else(|| format!("{:?} is not a hex digit", pair[1] as char))?;
        out.push((hi * 16 + lo) as u8);
    }
    Ok(out)
}

/// The first few characters of `text`, for a message that must not echo a whole chain.
fn truncate(text: &str) -> String {
    text.chars().take(32).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let entry = &decoy.noise_entries()[0];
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
        let entries = decoy.noise_entries();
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
        let entries = decoy.noise_entries();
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
        for (input, needle) in [
            ("<b 0xzz>", "not a hex digit"),
            ("<b 0xabc>", "odd count"),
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
        assert!(WarpDecoy::none().noise_entries().is_empty());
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
            decoy.noise_entries(),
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
