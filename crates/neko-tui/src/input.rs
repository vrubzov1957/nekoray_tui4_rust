use crate::action::Action;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[must_use]
pub fn map_key(mut k: KeyEvent, modal_active: bool) -> Option<Action> {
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
    if matches!(k.code, KeyCode::Enter)
        && (k.modifiers.contains(KeyModifiers::SHIFT) || k.modifiers.contains(KeyModifiers::ALT))
    {
        return Some(Action::ToggleAux);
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
        KeyCode::Char('e') => Some(Action::Details),
        KeyCode::Char('v') => Some(Action::Details),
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
        KeyCode::Char('z') => Some(Action::Zapret),
        KeyCode::Char('d') => Some(Action::Service),
        KeyCode::Char('b') => Some(Action::Engine),
        KeyCode::Char('A') => Some(Action::Autostart),
        KeyCode::Char('i') => Some(Action::Info),
        KeyCode::Char('m') => Some(Action::Connections),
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
mod tests {
    use super::*;
    #[test]
    fn russian_physical_hotkeys_are_normalized() {
        let key = KeyEvent::new(KeyCode::Char('п'), KeyModifiers::NONE);
        assert_eq!(map_key(key, false), Some(Action::Graph));
        let key = KeyEvent::new(KeyCode::Char('З'), KeyModifiers::SHIFT);
        assert_eq!(map_key(key, false), Some(Action::ProfileManager));
        let key = KeyEvent::new(KeyCode::Char('и'), KeyModifiers::NONE);
        assert_eq!(map_key(key, false), Some(Action::Engine));
    }

    #[test]
    fn f2_submits_a_modal_without_needing_a_modifier() {
        // Ctrl+Enter is unreliable across terminals (the modifier is routinely dropped), so F2 is
        // the guaranteed-to-work alternate submit binding. It must only fire inside a modal.
        let key = KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE);
        assert_eq!(map_key(key, true), Some(Action::Submit));
        assert_ne!(map_key(key, false), Some(Action::Submit));
    }
}
