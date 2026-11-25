// Tests extracted from `crates/neko-tui/src/console.rs` (lines 419-632) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;

fn press(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn code(key: KeyEvent) -> KeyCode {
    key.code
}

/// The whole reported defect in one test: the console sends `ESC`, `[`, `A`, and the interface has
/// to receive **one** Up — not Escape, not `[`, not `A`.
#[test]
fn a_console_arrow_sequence_becomes_the_arrow() {
    let mut decoder = VtDecoder::new();
    let now = Instant::now();
    assert!(decoder.feed(press(KeyCode::Char('\x1b')), now).is_empty());
    assert!(decoder.feed(press(KeyCode::Char('[')), now).is_empty());
    let decoded = decoder.feed(press(KeyCode::Char('A')), now);
    assert_eq!(decoded.len(), 1);
    assert_eq!(code(decoded[0]), KeyCode::Up);
    assert!(!decoder.is_pending());
}

/// Every arrow, because the four are the keys the report named.
#[test]
fn every_arrow_decodes_and_none_of_them_leak_a_character() {
    for (byte, expected) in [
        ('A', KeyCode::Up),
        ('B', KeyCode::Down),
        ('C', KeyCode::Right),
        ('D', KeyCode::Left),
        ('H', KeyCode::Home),
        ('F', KeyCode::End),
    ] {
        let mut decoder = VtDecoder::new();
        let now = Instant::now();
        decoder.feed(press(KeyCode::Char('\x1b')), now);
        decoder.feed(press(KeyCode::Char('[')), now);
        let decoded = decoder.feed(press(KeyCode::Char(byte)), now);
        assert_eq!(decoded.len(), 1, "{byte} is one key");
        assert_eq!(code(decoded[0]), expected, "{byte}");
        assert!(decoded[0].modifiers.is_empty(), "{byte}");
    }
}

/// A lone `Esc` is still `Esc`. This is the modal-close path that iteration 58 could not fix on its
/// own: with the flag set the press is `Char('\x1b')`, which no modal matches.
#[test]
fn a_lone_escape_is_delivered_after_the_timeout() {
    let mut decoder = VtDecoder::new();
    let start = Instant::now();
    assert!(decoder.feed(press(KeyCode::Char('\x1b')), start).is_empty());
    assert!(decoder.is_pending());
    assert!(
        decoder.tick(start + Duration::from_millis(1)).is_empty(),
        "it has not waited yet"
    );
    let decoded = decoder.tick(start + ESC_FLUSH);
    assert_eq!(decoded.len(), 1);
    assert_eq!(code(decoded[0]), KeyCode::Esc);
    assert!(!decoder.is_pending());
}

/// `Esc` followed quickly by another key delivers **both**, in order. Swallowing the second key is
/// the failure mode of a decoder that waits for a sequence without a fallback.
#[test]
fn an_escape_before_an_ordinary_key_delivers_both() {
    let mut decoder = VtDecoder::new();
    let now = Instant::now();
    decoder.feed(press(KeyCode::Char('\x1b')), now);
    let decoded = decoder.feed(press(KeyCode::Char('q')), now);
    assert_eq!(decoded.len(), 2);
    assert_eq!(code(decoded[0]), KeyCode::Esc);
    assert_eq!(code(decoded[1]), KeyCode::Char('q'));
}

/// The SS3 form (`ESC O A`) is what a few hosts send for arrows.
#[test]
fn the_ss3_form_decodes_to_the_same_arrows() {
    let mut decoder = VtDecoder::new();
    let now = Instant::now();
    decoder.feed(press(KeyCode::Char('\x1b')), now);
    decoder.feed(press(KeyCode::Char('O')), now);
    let decoded = decoder.feed(press(KeyCode::Char('B')), now);
    assert_eq!(decoded.len(), 1);
    assert_eq!(code(decoded[0]), KeyCode::Down);
}

/// The `~` family: PageUp/PageDown/Home/End/Delete/Insert, with and without a modifier field.
#[test]
fn the_tilde_family_decodes() {
    for (params, byte, expected) in [
        ("5", '~', KeyCode::PageUp),
        ("6", '~', KeyCode::PageDown),
        ("3", '~', KeyCode::Delete),
        ("1", '~', KeyCode::Home),
        ("4", '~', KeyCode::End),
        ("2", '~', KeyCode::Insert),
    ] {
        let mut decoder = VtDecoder::new();
        let now = Instant::now();
        decoder.feed(press(KeyCode::Char('\x1b')), now);
        decoder.feed(press(KeyCode::Char('[')), now);
        for character in params.chars() {
            assert!(
                decoder
                    .feed(press(KeyCode::Char(character)), now)
                    .is_empty(),
                "{params} is still being read"
            );
        }
        let decoded = decoder.feed(press(KeyCode::Char(byte)), now);
        assert_eq!(decoded.len(), 1, "{params}~");
        assert_eq!(code(decoded[0]), expected, "{params}~");
    }
}

/// `ESC [ 1 ; 2 A` is Shift+Up, and the modifier is the `1 + bits` value rather than the digit.
#[test]
fn a_modified_arrow_carries_its_modifiers() {
    let mut decoder = VtDecoder::new();
    let now = Instant::now();
    for character in ['\x1b', '[', '1', ';', '2'] {
        decoder.feed(press(KeyCode::Char(character)), now);
    }
    let decoded = decoder.feed(press(KeyCode::Char('A')), now);
    assert_eq!(decoded.len(), 1);
    assert_eq!(code(decoded[0]), KeyCode::Up);
    assert!(decoded[0].modifiers.contains(KeyModifiers::SHIFT));
}

/// A sequence this decoder does not know is replayed as its bytes, `Esc` first. Dropping them
/// would be a keystroke the user made and never saw.
#[test]
fn an_unknown_sequence_is_replayed_rather_than_dropped() {
    let mut decoder = VtDecoder::new();
    let now = Instant::now();
    for character in ['\x1b', '[', '9', ';', '7'] {
        decoder.feed(press(KeyCode::Char(character)), now);
    }
    let decoded = decoder.feed(press(KeyCode::Char('X')), now);
    let codes: Vec<KeyCode> = decoded.into_iter().map(|key| key.code).collect();
    assert_eq!(
        codes,
        vec![
            KeyCode::Esc,
            KeyCode::Char('['),
            KeyCode::Char('9'),
            KeyCode::Char(';'),
            KeyCode::Char('7'),
            KeyCode::Char('X'),
        ]
    );
}

/// The decoder is inert when the console already reports key events: a plain key passes through
/// untouched, which is the whole macOS path.
#[test]
fn an_ordinary_key_is_passed_through_untouched() {
    let mut decoder = VtDecoder::new();
    let decoded = decoder.feed(press(KeyCode::Char('z')), Instant::now());
    assert_eq!(decoded.len(), 1);
    assert_eq!(code(decoded[0]), KeyCode::Char('z'));
    assert!(!decoder.is_pending());
}

/// `KeyCode::Esc` from a console already in key-event mode is passed through, not held.
#[test]
fn an_already_parsed_escape_is_not_held() {
    let mut decoder = VtDecoder::new();
    let decoded = decoder.feed(press(KeyCode::Esc), Instant::now());
    assert_eq!(decoded.len(), 1);
    assert_eq!(code(decoded[0]), KeyCode::Esc);
    assert!(!decoder.is_pending());
}

/// A release is not a press: it neither continues nor ends a sequence (`ADR-0155`).
///
/// So a release of `[` leaves the decoder where it was, and the press that follows is what continues
/// the sequence. A decoder that took the release as the byte would have built `ESC A` out of a
/// keystroke the user never completed.
#[test]
fn a_release_does_not_disturb_a_pending_sequence() {
    let mut decoder = VtDecoder::new();
    let now = Instant::now();
    decoder.feed(press(KeyCode::Char('\x1b')), now);
    let mut release = press(KeyCode::Char('['));
    release.kind = KeyEventKind::Release;
    assert!(decoder.feed(release, now).is_empty());
    assert!(decoder.is_pending(), "the ESC is still waiting");
    assert!(
        decoder.feed(press(KeyCode::Char('[')), now).is_empty(),
        "the press continues the sequence"
    );
    let decoded = decoder.feed(press(KeyCode::Char('A')), now);
    assert_eq!(decoded.len(), 1);
    assert_eq!(code(decoded[0]), KeyCode::Up);
}

/// A non-key event flushes a held `ESC` rather than leaving it to be paired with the next press.
#[test]
fn a_resize_flushes_a_held_escape() {
    let mut decoder = VtDecoder::new();
    let now = Instant::now();
    decoder.feed(press(KeyCode::Char('\x1b')), now);
    let decoded = decoder.flush(now);
    assert_eq!(decoded.len(), 1);
    assert_eq!(code(decoded[0]), KeyCode::Esc);
    assert!(!decoder.is_pending());
}
