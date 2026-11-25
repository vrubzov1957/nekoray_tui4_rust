use crate::action::Action;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

/// Whether a terminal key event carries an intent the interface may act on.
///
/// A release is the far half of a press, not a second press. crossterm 0.29 added key-release
/// reporting to the Windows console backend (its changelog, "Add key release event for windows",
/// #745) and parses every `KEY_EVENT` record into `Press` or `Release`, so a Windows keystroke
/// arrives as both. A Unix terminal without the Kitty keyboard protocol — the ordinary macOS case —
/// reports only the press, which is why acting on both halves doubled every key on Windows alone.
///
/// `Repeat` is not a release: the Kitty protocol reports a held key as `Repeat`, and the Windows
/// console's own auto-repeat arrives as further `Press` events, so both must keep driving the
/// cursor and the lists.
#[must_use]
pub fn is_actionable(key: &KeyEvent) -> bool {
    matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat)
}

#[must_use]
pub fn map_key(mut k: KeyEvent, modal_active: bool) -> Option<Action> {
    if !is_actionable(&k) {
        return None;
    }
    normalize_russian_layout(&mut k);
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    let super_key = k.modifiers.contains(KeyModifiers::SUPER);
    if ctrl || super_key {
        match k.code {
            KeyCode::Char('c') if ctrl => return Some(Action::Quit),
            KeyCode::Char('v') => return Some(Action::Paste),
            KeyCode::Char('s') | KeyCode::Enter if modal_active => return Some(Action::Submit),
            _ => {}
        }
    }
    // Ctrl+Enter (the hint text's advertised submit key) is not something most terminals report
    // as a distinct event at all: without the Kitty keyboard protocol enabled, the modifier is
    // routinely dropped and only a plain Enter reaches the app, so a form modal's confirm key
    // never fires and the same Enter is already spoken for by per-field editing (newline in a
    // multi-line field, cycling to the next field). Ctrl+S, the other existing fallback above,
    // has the opposite problem: many terminals treat it as the XOFF flow-control byte and freeze
    // output before the keypress ever reaches this parser. F2 carries no modifier for the
    // terminal to swallow or intercept and is reported consistently, so it is the one binding
    // guaranteed to submit a form modal everywhere.
    if modal_active && k.code == KeyCode::F(2) {
        return Some(Action::Submit);
    }
    // Enter's modifiers are split, and the split is the point: Shift+Enter resets the whole runtime
    // and Alt+Enter keeps the AUX toggle. The AUX toggle loses nothing — `+` is its primary key and
    // stays — while the destructive action gets a key that is adjacent to Enter without being it.
    //
    // Shift+Enter is only the *primary* reset key where the terminal reports the modifier, which by
    // the note above is not most of them. There, the modifier is dropped and a plain Enter arrives,
    // which means "switch Primary" — not destructive, but also not the reset the user asked for.
    // That is why `\` below is not a convenience fallback: it is the half of the binding that always
    // arrives, and both keys are in the footer for exactly this reason.
    if k.code == KeyCode::Enter && k.modifiers.contains(KeyModifiers::SHIFT) {
        return Some(Action::ResetRuntime);
    }
    if k.code == KeyCode::Enter && k.modifiers.contains(KeyModifiers::ALT) {
        return Some(Action::ToggleAux);
    }
    // Checked here rather than in the `match` below so that no later arm can ever shadow it: this is
    // the binding that has to work in every terminal.
    if k.code == KeyCode::Char('\\') {
        return Some(Action::ResetRuntime);
    }
    // Terminals disagree about how Shift+digit is encoded. Some send the resulting US-layout
    // punctuation (`!`, `@`, …), others send the original digit plus a SHIFT modifier — particularly
    // when a non-US keyboard layout is active. The latter used to fall through to the ordinary
    // digit handler (`Sort(1)` for shift+1) or disappear for 5–9, so the AUX binding depended on
    // terminal/keymap representation. Recognize both forms before the unshifted digit arm.
    if k.modifiers.contains(KeyModifiers::SHIFT)
        && let KeyCode::Char(digit @ '1'..='9') = k.code
    {
        return digit
            .to_digit(10)
            .and_then(|slot| u8::try_from(slot).ok())
            .map(Action::ToggleAuxPinned);
    }
    match k.code {
        KeyCode::Char('?') => Some(Action::Help),
        KeyCode::Char('q') => Some(Action::Quit),
        KeyCode::Tab => Some(Action::SwitchPanel),
        KeyCode::Up | KeyCode::Char('k') => Some(Action::Up),
        KeyCode::Down | KeyCode::Char('j') => Some(Action::Down),
        KeyCode::PageUp => Some(Action::PageUp),
        KeyCode::PageDown => Some(Action::PageDown),
        KeyCode::Home => Some(Action::Home),
        KeyCode::End => Some(Action::End),
        KeyCode::Enter | KeyCode::Char(' ') => Some(Action::SelectConnect),
        KeyCode::Char('+') => Some(Action::ToggleAux),
        KeyCode::Char('!') => Some(Action::ToggleAuxPinned(1)),
        KeyCode::Char('@') => Some(Action::ToggleAuxPinned(2)),
        KeyCode::Char('#') => Some(Action::ToggleAuxPinned(3)),
        KeyCode::Char('$') => Some(Action::ToggleAuxPinned(4)),
        KeyCode::Char('%') => Some(Action::ToggleAuxPinned(5)),
        KeyCode::Char('^') => Some(Action::ToggleAuxPinned(6)),
        KeyCode::Char('&') => Some(Action::ToggleAuxPinned(7)),
        KeyCode::Char('*') => Some(Action::ToggleAuxPinned(8)),
        KeyCode::Char('(') => Some(Action::ToggleAuxPinned(9)),
        KeyCode::Char('_') => Some(Action::ToggleLan),
        KeyCode::Char('a') => Some(Action::AddServers),
        KeyCode::Char('p') => Some(Action::Paste),
        KeyCode::Char('e' | 'v') => Some(Action::Details),
        KeyCode::Char('D') | KeyCode::Delete => Some(Action::Delete),
        KeyCode::Char('y') => Some(Action::CopyServerUri),
        KeyCode::Char('Y') => Some(Action::CopyGroupUris),
        KeyCode::Char('E') => Some(Action::ExportJson),
        KeyCode::Char('I') => Some(Action::ImportJson),
        KeyCode::Char('l') => Some(Action::Latency),
        KeyCode::Char('L') => Some(Action::LatencyAll),
        KeyCode::Char('s') => Some(Action::Speed),
        KeyCode::Char('S') => Some(Action::SpeedAll),
        KeyCode::Char(c @ '0'..='4') => Some(Action::Sort(c as u8 - b'0')),
        KeyCode::Char('x') => Some(Action::Dedupe),
        KeyCode::Char('X') => Some(Action::GlobalDedupe),
        KeyCode::Char('u') => Some(Action::DropUnavailable),
        KeyCode::Char('g') => Some(Action::Graph),
        KeyCode::Char('o') => Some(Action::SystemProxy),
        KeyCode::Char('t') => Some(Action::Tun),
        // `shift+t` puts the TUN on the cursor's AUX channel (`ADR-0169`). Uppercase for the reason
        // `H`/`C` are: plain `t` already means the plane, and the two gestures differ in whether
        // they name a row. The Russian layout's `Е` is the same physical key and reaches this arm
        // through `normalize_russian_layout`.
        KeyCode::Char('T') => Some(Action::TunAux),
        // `shift+o` points the system proxy at the cursor's AUX channel (`ADR-0200`), the same shape
        // as `shift+t`: plain `o` is the machine-wide dial on the Primary, the uppercase form names a
        // row. The Russian layout's `Щ` is the same physical key and reaches this arm through
        // `normalize_russian_layout`.
        KeyCode::Char('O') => Some(Action::SystemProxyAux),
        KeyCode::Char('z') => Some(Action::Zapret),
        // Uppercase `H` (`shift+h`), deliberately distinct from the `z` above: the resolver and the
        // raw tier are two subsystems the header shows at once, so one key cannot mean both. It
        // moved off `shift+z` for reach: the resolver is the rarer toggle, so it takes the less
        // crowded neighbourhood, and `h` had no binding at all. The Russian layout's `'Р'` maps to
        // `'H'` in `normalize_russian_layout`, so the key survives a layout switch.
        KeyCode::Char('H') => Some(Action::Dns),
        // `shift+c` turns chain intent on or off (handbook §7.1, `CD-17`). Plain `c` stays free — the
        // only `c` this table has ever answered is `Ctrl+C` above — so the binding is the uppercase
        // form, like `shift+h`, and the Russian layout's `'С'` reaches it through
        // `normalize_russian_layout` (`CD-17` names that explicitly).
        KeyCode::Char('C') => Some(Action::Chain),
        // `shift+m` arms the third-level management mode (`ADR-0243`). Uppercase because plain `m`
        // opens the connection window, and the two are different subjects. The Russian layout's `Ь`
        // reaches this arm through `normalize_russian_layout`.
        KeyCode::Char('M') => Some(Action::MegaChainControl),
        // `w` shows or hides the WARP group beside `z`/`Z`, the other subsystem controls. The Russian
        // layout's `ц` reaches it through `normalize_russian_layout`; uppercase `W` has no WARP UI.
        //
        // `w` used to toggle the emergency channel, and the meaning moved rather than the key
        // (`ADR-0104`): reaching the channel is what the group is *for*, so it sits on `Enter`
        // inside the view, where the profile it acts on is the one under the cursor. A key that
        // reveals a group and a key that starts a tunnel cannot be the same key, because the
        // second is only meaningful once the first has been pressed.
        //
        // Gated with the subsystem (`ADR-0084`): both arms name `Action` variants that do not exist
        // in a default build, and a mapping to an action nothing handles would be a key the footer
        // does not list but the reducer would still receive.
        KeyCode::Char('w') => Some(Action::WarpGroup),
        // `Shift+F` saves the snapshot and `f` restores it (snapshot handbook §13.1). The uppercase
        // form is the destructive one and the lowercase one is the read-then-confirm, which is the
        // same shape `D`/`d` and `S`/`s` already have. The Russian layout's `А`/`а` arrive here
        // through `normalize_russian_layout`, so both layouts work with no extra binding.
        KeyCode::Char('F') => Some(Action::LayerCapture),
        KeyCode::Char('f') => Some(Action::LayerRestore),
        KeyCode::Char('d') => Some(Action::Service),
        KeyCode::Char('b') => Some(Action::Engine),
        KeyCode::Char('A') => Some(Action::Autostart),
        KeyCode::Char('i') => Some(Action::Info),
        KeyCode::Char('m') => Some(Action::Connections),
        // `n` opens the Share-over-LAN modal (`D-01`). Plain `n` was free by the registry — the
        // occupied neighbours are `Shift+N` (new group, which creates a group and switches no
        // runtime) and the `m` window's own `n`, which this key *is* when that window is up. The
        // Russian layout's `т` reaches it through `normalize_russian_layout`, so the key survives a
        // layout switch exactly as `shift+c` does.
        KeyCode::Char('n') => Some(Action::Share),
        KeyCode::Char('[') => Some(Action::PrevGroup),
        KeyCode::Char(']') => Some(Action::NextGroup),
        KeyCode::Char('N') => Some(Action::NewGroup),
        KeyCode::Char('G') => Some(Action::GroupManager),
        KeyCode::Char('U') => Some(Action::RefreshSubscription),
        KeyCode::Char('R') => Some(Action::RefreshAll),
        KeyCode::Char('P') => Some(Action::ProfileManager),
        KeyCode::Esc => Some(Action::Cancel),
        _ => None,
    }
}

/// The Latin key a Russian-layout press stands for, for a modal's **command** keys (`D-18`, `R-10`).
///
/// [`map_key`] normalises the whole event before matching, which is right for the global hotkeys and
/// wrong for a modal: `handle_modal_key` compares raw `KeyCode`s, and the modals that take text
/// (`edit_text`) must keep the raw character — a Cyrillic letter typed into a field has to stay
/// Cyrillic. So the mapping is exposed per key, and only the command branches of the Share and
/// Connections modals call it. Everything else in a modal keeps comparing `key.code`.
///
/// This is the narrow entry point `R-10` asks for: "normalisation applies to command keys only".
/// A general normalisation inside `handle_modal_key` would break every text field in every modal,
/// which is exactly the failure `D-18` records as rejected.
#[must_use]
pub fn normalized_code(code: KeyCode) -> KeyCode {
    let mut event = KeyEvent::new(code, KeyModifiers::NONE);
    normalize_russian_layout(&mut event);
    event.code
}

/// Preserve physical hotkeys when the user accidentally has the Russian keyboard layout active.
/// This mirrors the established `NekoTUI` UX without depending on OS keyboard APIs.
fn normalize_russian_layout(k: &mut KeyEvent) {
    let KeyCode::Char(ch) = k.code else {
        return;
    };
    let mapped = match ch {
        'й' => 'q',
        'Й' => 'Q',
        'ц' => 'w',
        'Ц' => 'W',
        'у' => 'e',
        'У' => 'E',
        'к' => 'r',
        'К' => 'R',
        'е' => 't',
        'Е' => 'T',
        'н' => 'y',
        'Н' => 'Y',
        'г' => 'u',
        'Г' => 'U',
        'ш' => 'i',
        'Ш' => 'I',
        'щ' => 'o',
        'Щ' => 'O',
        'з' => 'p',
        'З' => 'P',
        'х' => '[',
        'Х' => '{',
        'ъ' => ']',
        'Ъ' => '}',
        'ф' => 'a',
        'Ф' => 'A',
        'ы' => 's',
        'Ы' => 'S',
        'в' => 'd',
        'В' => 'D',
        'а' => 'f',
        'А' => 'F',
        'п' => 'g',
        'П' => 'G',
        'р' => 'h',
        'Р' => 'H',
        'о' => 'j',
        'О' => 'J',
        'л' => 'k',
        'Л' => 'K',
        'д' => 'l',
        'Д' => 'L',
        'я' => 'z',
        'Я' => 'Z',
        'ч' => 'x',
        'Ч' => 'X',
        'с' => 'c',
        'С' => 'C',
        'м' => 'v',
        'М' => 'V',
        'и' => 'b',
        'И' => 'B',
        'т' => 'n',
        'Т' => 'N',
        'ь' => 'm',
        'Ь' => 'M',
        _ => ch,
    };
    k.code = KeyCode::Char(mapped);
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod mega_key_tests {
    use super::*;

    /// `shift+m` arms the mode, and the Russian layout's `Ь` is the same physical key (`ADR-0243`).
    #[test]
    fn shift_m_arms_the_mega_chain_mode() {
        let key = KeyEvent::new(KeyCode::Char('M'), KeyModifiers::SHIFT);
        assert_eq!(map_key(key, false), Some(Action::MegaChainControl));
        let key = KeyEvent::new(KeyCode::Char('Ь'), KeyModifiers::SHIFT);
        assert_eq!(map_key(key, false), Some(Action::MegaChainControl));
    }
}
