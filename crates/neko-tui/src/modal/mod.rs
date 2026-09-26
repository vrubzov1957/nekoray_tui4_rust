use crate::{
    action::{BINDINGS, HotkeyContext},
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
    let (px, py) = match modal {
        ModalState::Help => (82, 86),
        ModalState::ServerDetails { .. } => (82, 82),
        _ => (74, 72),
    };
    let area = centered(px, py, frame.area());
    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::BLUE))
        .style(Style::default().bg(theme::MANTLE).fg(theme::TEXT));
    match modal {
        ModalState::Help => {
            let mut lines = Vec::new();
            for context in [HotkeyContext::Global, HotkeyContext::Servers, HotkeyContext::Runtime, HotkeyContext::Groups, HotkeyContext::Profiles, HotkeyContext::Modal] {
                lines.push(Line::from(Span::styled(format!(" {:?} ", context), Style::default().fg(theme::PURPLE).add_modifier(Modifier::BOLD))));
                for b in BINDINGS.iter().filter(|b| b.context == context) {
                    lines.push(Line::from(vec![
                        Span::styled(format!("{:>12}", b.key), Style::default().fg(theme::BLUE).add_modifier(Modifier::BOLD)),
                        Span::raw("  "), Span::raw(b.label),
                    ]));
                }
            }
            frame.render_widget(Paragraph::new(lines).block(block.title(" Help / hotkeys ")).wrap(Wrap { trim: false }), area);
        }
        ModalState::AddServers { input, title, .. } => frame.render_widget(
            Paragraph::new(input.as_str()).block(block.title(format!(" {title} · Ctrl+Enter/F2 preview · Esc cancel "))).wrap(Wrap { trim: false }), area),
        ModalState::ServerDetails { title, body, .. } => frame.render_widget(
            Paragraph::new(body.as_str())
                .block(block.title(format!(" {title} · Y copy URI · E edit · D delete · Esc close ")))
                .wrap(Wrap { trim: false }),
            area,
        ),
        ModalState::EditServer { input, .. } => frame.render_widget(
            Paragraph::new(input.as_str()).block(block.title(" Edit server · one URI/config · Ctrl+Enter/F2 save · Esc cancel ")).wrap(Wrap { trim: false }), area),
        ModalState::ConfirmDelete => frame.render_widget(Paragraph::new("Delete cursor server? Enter confirms, Esc cancels.").block(block.title(" Confirm delete ")), area),
        ModalState::NewGroup { name, subscription, url, field, error, manager_index, .. } => {
            let active = match *field { 0 => "name", 1 => "kind", _ => "url" };
            let error_line = error.as_deref().map_or(String::new(), |value| format!("\n\nError: {value}"));
            let back = if manager_index.is_some() { "back to groups" } else { "cancel" };
            frame.render_widget(
                Paragraph::new(format!(
                    "{} Name: {name}\n{} Kind: {}\n{} URL: {}{}\n\nField: {active} · Tab/Shift+Tab switches · ←/→/Space toggles kind · Ctrl+Enter/F2 saves · Esc {back}{error_line}",
                    if *field == 0 { ">" } else { " " },
                    if *field == 1 { ">" } else { " " },
                    if *subscription { "subscription" } else { "manual" },
                    if *field == 2 { ">" } else { " " },
                    if *subscription { url.as_str() } else { "(disabled for manual group)" },
                    if *subscription && url.trim().is_empty() { "  [required]" } else { "" },
                ))
                .block(block.title(" New group "))
                .wrap(Wrap { trim: false }),
                area,
            );
        }
        ModalState::EditGroup { name, subscription, url, field, error, manager_index, .. } => {
            let active = match *field { 0 => "name", 1 => "kind", _ => "url" };
            let error_line = error.as_deref().map_or(String::new(), |value| format!("\n\nError: {value}"));
            let back = if manager_index.is_some() { "back to groups" } else { "cancel" };
            frame.render_widget(
                Paragraph::new(format!(
                    "{} Name: {name}\n{} Kind: {}\n{} URL: {}{}\n\nField: {active} · Tab/Shift+Tab switches · ←/→/Space toggles kind · Ctrl+Enter/F2 saves · Esc {back}{error_line}",
                    if *field == 0 { ">" } else { " " },
                    if *field == 1 { ">" } else { " " },
                    if *subscription { "subscription" } else { "manual" },
                    if *field == 2 { ">" } else { " " },
                    if *subscription { url.as_str() } else { "(disabled for manual group)" },
                    if *subscription && url.trim().is_empty() { "  [required]" } else { "" },
                ))
                .block(block.title(" Edit group "))
                .wrap(Wrap { trim: false }),
                area,
            );
        }
        ModalState::GroupDeleteConfirm { name, error, .. } => {
            let error_line = error.as_deref().map_or(String::new(), |value| format!("\n\nError: {value}"));
            frame.render_widget(
                Paragraph::new(format!(
                    "Delete group '{name}'?\n\nThis keeps the store/runtime invariants: the last group and an actively used group cannot be removed.\n\nEnter confirms · Esc returns to group manager{error_line}"
                ))
                .block(block.title(" Delete group "))
                .wrap(Wrap { trim: false }),
                area,
            );
        }
        ModalState::GroupManager { index, error } => {
            let current_id = state.status.current_group_id;
            let row_count = state.groups.len().max(1); // "(no groups)" still occupies one line
            let body = state.groups.iter().enumerate().map(|(i, g)| {
                let selected = if i == *index { ">" } else { " " };
                let current = if Some(g.id) == current_id { "*" } else { " " };
                format!("{selected}{current} {:>2}. {} · {:?} · {} srv · rev {}", i + 1, g.name, g.kind, g.server_count, g.revision)
            }).collect::<Vec<_>>().join("\n");
            let body = if body.is_empty() { "(no groups)".into() } else { body };
            let error_line = error.as_deref().map_or(String::new(), |value| format!("\n\nError: {value}"));
            let hint = format!("* current · ↑↓ select (wraps) · Shift+↑↓ / KJ reorder · Enter switch · N new · e edit · D delete · r reload · Esc close{error_line}");
            // The row list can outgrow the popup once there are more groups than fit on screen, so
            // the cursor line has to stay inside the viewport instead of scrolling out from under
            // it. `hint` follows the same trailing lines it always has (a blank separator plus the
            // hint/error text), counted here so scrolling still reveals it once the cursor nears
            // the end of the list rather than stranding it below the visible area.
            let trailing_lines = 1 + u16::try_from(hint.matches('\n').count() + 1).unwrap_or(1);
            let total_lines = u16::try_from(row_count).unwrap_or(u16::MAX).saturating_add(trailing_lines);
            let visible_lines = area.height.saturating_sub(2); // minus the block's top/bottom border
            let cursor_line = u16::try_from(*index).unwrap_or(0);
            let max_offset = total_lines.saturating_sub(visible_lines);
            let offset = cursor_line
                .saturating_sub(visible_lines.saturating_sub(1))
                .min(max_offset);
            frame.render_widget(
                Paragraph::new(format!("{body}\n\n{hint}"))
                    .block(block.title(" Groups "))
                    .wrap(Wrap { trim: false })
                    .scroll((offset, 0)),
                area,
            );
        }
        ModalState::ProfileManager { index } => {
            let body = state.profiles.iter().enumerate().map(|(i, p)| {
                format!("{} {} · {:?} · final {:?}{}", if i == *index { ">" } else { " " }, p.name, p.mode, p.final_outbound, if p.active { "  [active]" } else { "" })
            }).collect::<Vec<_>>().join("\n");
            frame.render_widget(Paragraph::new(format!("{body}\n\n↑↓ select · Enter activate · N new · e edit · r rules · D delete · Esc close")).block(block.title(" Profiles ")), area);
        }
        ModalState::ProfileEdit { profile_id, name, mode, final_outbound, field } => {
            let active = match *field { 0 => "name", 1 => "mode", _ => "final" };
            let title = if profile_id.is_some() { " Edit profile " } else { " New profile " };
            frame.render_widget(Paragraph::new(format!(
                "Name: {name}\nMode: {mode:?}\nFinal outbound: {final_outbound:?}\n\nField: {active} · Tab switches · ←/→ changes enum · Ctrl+Enter/F2 saves"
            )).block(block.title(title)), area);
        }
        ModalState::SplitRules { profile_name, rules, index, .. } => {
            let body = rules.iter().enumerate().map(|(i, r)| format!(
                "{} {:>2}. [{}] {:?}/{:?}  {}",
                if i == *index { ">" } else { " " }, i + 1, if r.enabled { "x" } else { " " }, r.action, r.kind, r.value
            )).collect::<Vec<_>>().join("\n");
            let body = if body.is_empty() { "(no rules)".into() } else { body };
            frame.render_widget(Paragraph::new(format!(
                "{body}\n\nFirst match wins. ↑↓ select · a add · e edit · Space enable/disable · D delete · Esc close"
            )).block(block.title(format!(" Split rules · {profile_name} "))).wrap(Wrap { trim: false }), area);
        }
        ModalState::SplitRuleEdit { rule_id, action, kind, value, enabled, field, .. } => {
            let active = match *field { 0 => "action", 1 => "kind", 2 => "value", _ => "enabled" };
            let title = if rule_id.is_some() { " Edit split rule " } else { " New split rule " };
            frame.render_widget(Paragraph::new(format!(
                "Action: {action:?}\nKind: {kind:?}\nValue: {value}\nEnabled: {}\n\nField: {active} · Tab switches · ←/→ changes enum · Space toggles enabled · Ctrl+Enter/F2 saves",
                if *enabled { "yes" } else { "no" }
            )).block(block.title(title)).wrap(Wrap { trim: false }), area);
        }
        ModalState::Connections { flows, error } => {
            let slots = state.runtime.applied.connections.iter()
                .filter(|connection| state.effective_connection(connection.server_id).is_some())
                .map(|c| format!(
                    "{} {} · {}{}", if c.primary { "PRIMARY" } else { "AUX" }, c.server_id, c.socks_addr, if c.share_lan { " · LAN" } else { "" }
                )).collect::<Vec<_>>().join("\n");
            let live = flows.iter().take(80).map(|flow| {
                let target = flow.host.as_deref().or(flow.destination.as_deref()).unwrap_or("-");
                let process = flow.process.as_deref().map_or(String::new(), |value| format!(" · {value}"));
                let rule = flow.rule.as_deref().map_or(String::new(), |value| format!(" · rule={value}"));
                format!("{:?} {:<4} {} -> {} · ↑{} ↓{}{}{}", flow.slot, flow.network.as_deref().unwrap_or("-"), flow.source.as_deref().unwrap_or("-"), target, flow.upload, flow.download, process, rule)
            }).collect::<Vec<_>>().join("\n");
            let error_line = error.as_deref().map_or(String::new(), |value| format!("\nController: {value}\n"));
            let body = format!(
                "Runtime slots:\n{}\n{}\nLive sing-box flows (refresh 1s):\n{}\n\nr refresh · Esc close",
                if slots.is_empty() { "(none)" } else { &slots }, error_line, if live.is_empty() { "(none)" } else { &live }
            );
            frame.render_widget(Paragraph::new(body).block(block.title(" Active connections / live flows ")).wrap(Wrap { trim: false }), area);
        }
        ModalState::Info { body } => frame.render_widget(Paragraph::new(body.as_str()).block(block.title(" Runtime / backend info ")).wrap(Wrap { trim: false }), area),
        ModalState::ImportPreview { format, valid, invalid, duplicates, warnings, .. } => {
            let warning_text = if warnings.is_empty() { "none".into() } else { warnings.iter().take(12).map(|x| format!("• {x}")).collect::<Vec<_>>().join("\n") };
            frame.render_widget(Paragraph::new(format!(
                "Detected: {format}\nValid: {valid}\nDuplicates: {duplicates}\nInvalid: {invalid}\n\nMapping / repair warnings:\n{warning_text}\n\nEnter applies atomically · Esc cancels"
            )).block(block.title(" Import preview ")).wrap(Wrap { trim: false }), area);
        }
        ModalState::ConfigImportConfirm { source, bytes, .. } => {
            frame.render_widget(
                Paragraph::new(format!(
                    "Source: {source}\nSize: {bytes} bytes\n\nThis is a FULL configuration restore. Groups, servers, subscriptions, profiles, split rules and app settings will replace the current configuration. Runtime must be stopped.\n\nThe backup contains proxy credentials. Its raw JSON is intentionally not shown in this dialog.\n\nEnter / Ctrl+S  restore configuration\nEsc             cancel"
                ))
                .block(block.title(" Restore full JSON configuration "))
                .wrap(Wrap { trim: false }),
                area,
            );
        }
        ModalState::TunAuthorization { message } => frame.render_widget(Paragraph::new(format!("{message}\n\nThe normal daemon stays unprivileged; only the TUN sidecar/helper may elevate.\nEsc closes this message.")).block(block.title(" TUN authorization ")).wrap(Wrap { trim: false }), area),
        ModalState::BackendTransition { target, uninstall_service } => {
            let target_name = match target {
                neko_domain::BackendMode::Embedded => "Temporary (embedded)",
                neko_domain::BackendMode::Daemon => "Background (service)",
            };
            let title = if *uninstall_service {
                " Remove background service "
            } else {
                " Switch engine "
            };
            let action = if *uninstall_service {
                "The installed background service will be removed and the Temporary engine will be opened."
            } else {
                "The backend engine will be switched."
            };
            frame.render_widget(
                Paragraph::new(format!(
                    "{action}\n\nTarget: {target_name}\n\nThe current proxy/TUN connection will be disconnected. After the switch, connect to the desired server again.\n\nEnter / Ctrl+S  confirm\nEsc             cancel"
                ))
                .block(block.title(title))
                .wrap(Wrap { trim: false }),
                area,
            );
        }
        ModalState::QuitRuntime => frame.render_widget(Paragraph::new("Embedded mode owns the running sing-box processes.\n\nEnter / Ctrl+S  stop runtime and quit safely\nEsc             cancel\n\nLeaving runtime behind is intentionally unavailable without a successful daemon handoff.").block(block.title(" Runtime is active ")).wrap(Wrap { trim: false }), area),
        ModalState::Error { message } => frame.render_widget(Paragraph::new(message.as_str()).block(block.title(" Error ")).wrap(Wrap { trim: false }), area),
    }
}
