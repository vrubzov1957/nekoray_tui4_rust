use crate::{
    action::Action,
    state::{FocusPanel, GraphMode, ModalState, ServerSort, UiState},
};

pub fn reduce_local(state: &mut UiState, action: Action, viewport_rows: usize) {
    if state.modal.is_some() {
        match action {
            Action::Cancel => state.modal = None,
            Action::Help => state.modal = Some(ModalState::Help),
            _ => {}
        }
        return;
    }
    match action{Action::Help=>state.modal=Some(ModalState::Help),Action::SwitchPanel=>state.focus=if state.focus==FocusPanel::Servers{FocusPanel::Log}else{FocusPanel::Servers},Action::Up=>move_cursor(state,-1,viewport_rows),Action::Down=>move_cursor(state,1,viewport_rows),Action::PageUp=>move_cursor(state,-(viewport_rows as isize),viewport_rows),Action::PageDown=>move_cursor(state,viewport_rows as isize,viewport_rows),Action::Home=>set_pos(state,0,viewport_rows),Action::End=>{if !state.catalog.projection.is_empty(){set_pos(state,state.catalog.projection.len()-1,viewport_rows)}},Action::Graph=>state.graph=match state.graph{GraphMode::Off=>GraphMode::Primary,GraphMode::Primary=>GraphMode::All,GraphMode::All=>GraphMode::Off},Action::Sort(n)=>{state.sort=match n{1=>ServerSort::Name,2=>ServerSort::Latency,3=>ServerSort::Speed,4=>ServerSort::Traffic,_=>ServerSort::Original};state.catalog.rebuild_projection(state.sort);if let Some(pos)=state.catalog.cursor_pos(state.cursor_id){ensure_visible(state,pos,viewport_rows);}},Action::AddServers=>state.modal=Some(ModalState::AddServers{input:String::new()}),Action::Delete=>state.modal=Some(ModalState::ConfirmDelete),Action::NewGroup=>state.modal=Some(ModalState::NewGroup{name:String::new(),subscription:false,url:String::new()}),Action::GroupManager=>state.modal=Some(ModalState::GroupManager),Action::ProfileManager=>state.modal=Some(ModalState::ProfileManager),Action::Service=>state.modal=Some(ModalState::Service),Action::Connections=>state.modal=Some(ModalState::Connections),Action::Tun=>state.flash=Some("TUN requires platform elevation; bootstrap exposes explicit authorization error".into()),Action::SystemProxy=>state.flash=Some("system proxy is managed by platform adapter; enable flow is not wired to this PoC hotkey".into()),Action::Speed=>state.flash=Some("speed-test controller is deferred in bootstrap PoC".into()),Action::Dedupe|Action::DropUnavailable|Action::RefreshAll=>state.flash=Some("bulk operation is not exposed in the bootstrap UI yet".into()),_=>{}}
}
fn move_cursor(s: &mut UiState, delta: isize, rows: usize) {
    let len = s.catalog.projection.len();
    if len == 0 {
        return;
    }
    let cur = s.catalog.cursor_pos(s.cursor_id).unwrap_or(0);
    let next = cur.saturating_add_signed(delta).min(len - 1);
    set_pos(s, next, rows)
}
fn set_pos(s: &mut UiState, pos: usize, rows: usize) {
    s.cursor_id = s.catalog.row_by_projection(pos).map(|r| r.id);
    ensure_visible(s, pos, rows)
}
fn ensure_visible(s: &mut UiState, pos: usize, rows: usize) {
    if pos < s.viewport_start {
        s.viewport_start = pos;
    } else if rows > 0 && pos >= s.viewport_start + rows {
        s.viewport_start = pos + 1 - rows;
    }
}
