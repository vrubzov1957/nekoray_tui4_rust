use crate::{
    action::BINDINGS,
    layout::centered,
    state::{ModalState, UiState},
    theme,
};
use ratatui::{
    Frame,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};
pub fn render(frame: &mut Frame, state: &UiState) {
    let Some(modal) = &state.modal else {
        return;
    };
    let area = centered(74, 72, frame.area());
    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::BLUE))
        .style(Style::default().bg(theme::MANTLE).fg(theme::TEXT));
    match modal{ModalState::Help=>{let lines=BINDINGS.iter().map(|b|Line::from(vec![Span::styled(format!("{:>10}",b.key),Style::default().fg(theme::BLUE).add_modifier(Modifier::BOLD)),Span::raw("  "),Span::raw(b.label)])).collect::<Vec<_>>();frame.render_widget(Paragraph::new(lines).block(block.title(" Help / hotkeys ")).wrap(Wrap{trim:false}),area);},ModalState::AddServers{input}=>frame.render_widget(Paragraph::new(input.as_str()).block(block.title(" Add servers — paste URIs/config, Ctrl+Enter to preview ")).wrap(Wrap{trim:false}),area),ModalState::ServerDetails{title,body}=>frame.render_widget(Paragraph::new(body.as_str()).block(block.title(format!(" {title} "))).wrap(Wrap{trim:false}),area),ModalState::ConfirmDelete=>frame.render_widget(Paragraph::new("Delete cursor server? Enter confirms, Esc cancels.").block(block.title(" Confirm delete ")),area),ModalState::NewGroup{name,subscription,url}=>frame.render_widget(Paragraph::new(format!("Name: {name}\nKind: {}\nURL: {url}\n\nCtrl+Enter saves; press Tab in this bootstrap modal to toggle manual/subscription.",if *subscription{"subscription"}else{"manual"})).block(block.title(" New group ")),area),ModalState::GroupManager=>{let body=state.groups.iter().enumerate().map(|(i,g)|format!("{:>2}. {} · {:?} · {} srv",i+1,g.name,g.kind,g.server_count)).collect::<Vec<_>>().join("\n");frame.render_widget(Paragraph::new(body).block(block.title(" Groups ")),area)},ModalState::ProfileManager=>{let body=state.profiles.iter().map(|p|format!("{} · {:?} · final {:?}{}",p.name,p.mode,p.final_outbound,if p.active{"  [active]"}else{""})).collect::<Vec<_>>().join("\n");frame.render_widget(Paragraph::new(body).block(block.title(" Profiles ")),area)},ModalState::Service=>frame.render_widget(Paragraph::new("Daemon/service controls are available via `nekotuid service ...`.\nThe TUI uses daemon automatically when discovery+auth succeeds.").block(block.title(" Service ")),area),ModalState::Connections=>{let body=state.runtime.applied.connections.iter().map(|c|format!("{} {} · {}{}",if c.primary{"PRIMARY"}else{"AUX"},c.server_id,c.socks_addr,if c.share_lan{" · LAN"}else{""})).collect::<Vec<_>>().join("\n");frame.render_widget(Paragraph::new(if body.is_empty(){"No active connections".into()}else{body}).block(block.title(" Active connections ")),area)},ModalState::ImportPreview{token:_,valid,invalid,duplicates}=>frame.render_widget(Paragraph::new(format!("Valid: {valid}\nDuplicates: {duplicates}\nInvalid: {invalid}\n\nEnter applies atomically, Esc cancels.")).block(block.title(" Import preview ")),area),ModalState::Error{message}=>frame.render_widget(Paragraph::new(message.as_str()).block(block.title(" Error ")).wrap(Wrap{trim:false}),area)}
}
