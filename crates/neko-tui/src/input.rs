use crate::action::Action;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
pub fn map_key(k: KeyEvent) -> Option<Action> {
    if k.modifiers.contains(KeyModifiers::CONTROL) {
        return match k.code {
            KeyCode::Char('c') => Some(Action::Quit),
            KeyCode::Char('s') | KeyCode::Enter => Some(Action::Submit),
            _ => None,
        };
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
        KeyCode::Char('e') | KeyCode::Char('v') => Some(Action::Details),
        KeyCode::Char('D') | KeyCode::Delete => Some(Action::Delete),
        KeyCode::Char('l') | KeyCode::Char('L') => Some(Action::Latency),
        KeyCode::Char('s') | KeyCode::Char('S') => Some(Action::Speed),
        KeyCode::Char(c @ '0'..='4') => Some(Action::Sort(c as u8 - b'0')),
        KeyCode::Char('x') | KeyCode::Char('X') => Some(Action::Dedupe),
        KeyCode::Char('u') => Some(Action::DropUnavailable),
        KeyCode::Char('g') => Some(Action::Graph),
        KeyCode::Char('o') => Some(Action::SystemProxy),
        KeyCode::Char('t') => Some(Action::Tun),
        KeyCode::Char('d') => Some(Action::Service),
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
