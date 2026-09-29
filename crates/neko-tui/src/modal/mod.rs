use crate::{
    action::{BINDINGS, HotkeyContext},
    layout::centered,
    state::{ModalState, UiState},
    theme,
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Margin},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};
use std::net::Ipv4Addr;

/// The rows of the `Groups` modal, in the order `[`/`]` walks: the virtual `Zapret` entry first,
/// while the raw tier is enabled, then every stored group in the order `state.group_sort` asks for.
///
/// One function rather than an inline `map`, because the offset it introduces is a contract shared
/// with the input handler (`app.rs`, `ModalState::GroupManager`): that handler moves `index` over the
/// SAME range this renders, so position 0 means one thing in both files — the virtual entry when it
/// is present, the first stored group otherwise. A row list computed here and a cursor computed
/// there is exactly the kind of drift that makes `>` point at one row while Enter acts on another.
///
/// The order is `state.group_order()`'s, which is also `group_ref_at`'s and the group bar's: the
/// sort is a property of the *view*, so every surface that numbers or walks the list has to read the
/// same permutation or the modal would list rows the `]` key does not visit.
///
/// Two markers per row: `>` is the cursor, `*` is what the main table is showing right now —
/// `status.current_group_id` for a stored group, `zapret_view` for the virtual one. The virtual row
/// carries the type `Zapret` (where a stored row prints `Manual`/`Subscription`) because the modal's
/// job is to say what kind of entry each line is.
pub(crate) fn group_manager_rows(state: &UiState, index: usize) -> Vec<String> {
    let mut rows = Vec::new();
    let offset = usize::from(state.zapret_entry_present());
    if offset > 0 {
        let selected = if index == 0 { ">" } else { " " };
        let current = if state.zapret_view { "*" } else { " " };
        rows.push(format!(
            "{selected}{current} {:>2}. Zapret · Zapret · {} strategies · virtual",
            1,
            state.zapret_strategies().len()
        ));
    }
    let current_id = state.status.current_group_id;
    rows.extend(state.group_order().iter().enumerate().map(|(i, &group)| {
        let position = i + offset;
        let g = &state.groups[group];
        let selected = if position == index { ">" } else { " " };
        let current = if Some(g.id) == current_id { "*" } else { " " };
        format!(
            "{selected}{current} {:>2}. {} · {:?} · {} srv · rev {}",
            position + 1,
            g.name,
            g.kind,
            g.server_count,
            g.revision
        )
    }));
    rows
}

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
                lines.push(Line::from(Span::styled(format!(" {context:?} "), Style::default().fg(theme::PURPLE).add_modifier(Modifier::BOLD))));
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
            let rows = group_manager_rows(state, *index);
            let body = if rows.is_empty() { "(no groups)".to_string() } else { rows.join("\n") };
            let error_line = error.as_deref().map_or(String::new(), |value| format!("\n\nError: {value}"));
            let hint = format!("* current · ↑↓ select (wraps) · s sort · Shift+↑↓ / KJ reorder · Enter switch · N new · e edit · D delete · r reload · Esc close{error_line}");
            // The hotkey hint has to stay pinned to the bottom of the modal. Folding it into the
            // same scrolling paragraph let it ride along with the row list and disappear off the
            // bottom edge as soon as the cursor moved down a list taller than the viewport — the
            // regression this restores. Splitting the modal into a scrolling row area plus a
            // fixed footer keeps the hints visible wherever the (now wrapping) selection sits.
            let inner = area.inner(Margin { horizontal: 1, vertical: 1 });
            if inner.width == 0 || inner.height == 0 {
                return;
            }
            let footer = format!("\n{hint}");
            // Keep at least one row for the list so the footer never swallows the whole body.
            let footer_height = wrapped_line_count(&footer, inner.width)
                .min(inner.height.saturating_sub(1).max(1));
            let chunks = Layout::vertical([Constraint::Min(1), Constraint::Length(footer_height)]).split(inner);
            let list = chunks[0];
            let line_counts: Vec<u16> = if rows.is_empty() {
                vec![wrapped_line_count("(no groups)", list.width)]
            } else {
                rows.iter().map(|row| wrapped_line_count(row, list.width)).collect()
            };
            let cursor_start = line_counts.iter().take(*index).fold(0u16, |acc, &n| acc.saturating_add(n));
            let cursor_height = line_counts.get(*index).copied().unwrap_or(1);
            let total_lines = line_counts.iter().fold(0u16, |acc, &n| acc.saturating_add(n));
            let max_offset = total_lines.saturating_sub(list.height);
            let cursor_end = cursor_start.saturating_add(cursor_height);
            let offset = cursor_end.saturating_sub(list.height).min(max_offset);
            // The active sort is in the *title* rather than only in the flash: the flash expires, and
            // a list that is visibly in an order the user did not arrange needs to keep saying so.
            // `added` is the name for `GroupSort::Original` — "the order they were added in", which
            // is what it is until a group is dragged.
            frame.render_widget(
                block.title(format!(" Groups · sort: {} ", state.group_sort.label())),
                area,
            );
            frame.render_widget(
                Paragraph::new(body).wrap(Wrap { trim: false }).scroll((offset, 0)),
                list,
            );
            frame.render_widget(
                Paragraph::new(footer).wrap(Wrap { trim: false }),
                chunks[1],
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
            // The machine's own LAN address, shown once at the top and substituted into every
            // LAN-shared row below. A listener published on `0.0.0.0` has no dialable address of its
            // own, so `0.0.0.0:2081` is what the listener carries and never what a user should type;
            // this is the fact that turns the former into the latter.
            let lan_ip = neko_platform::net::local_ipv4();
            let lan_line = match lan_ip {
                Some(ip) => format!("This machine on the LAN: {ip}  (another device points here)"),
                None => "This machine's LAN address could not be determined; LAN-shared rows show a local endpoint".to_owned(),
            };
            let slots = state.runtime.applied.connections.iter()
                .filter(|connection| state.effective_connection(connection.server_id).is_some())
                .map(|c| format!(
                    "{} {} · {}{}", if c.primary { "PRIMARY" } else { "AUX" }, c.server_id, dialable(&c.socks_addr, lan_ip), if c.share_lan { " · LAN" } else { "" }
                )).collect::<Vec<_>>().join("\n");
            // The zapret exits belong in this list because they *are* AUX channels: a strategy is a
            // way out of the machine, and a way out of the machine that only some traffic takes is
            // exactly what an AUX channel is. Each row names the **local** endpoint a client dials —
            // `127.0.0.1:<published port>` — because that is the string a user pastes into a client,
            // and it is the one address-shaped thing an exit legitimately has. It is not the *remote*
            // address a server row carries: an exit's traffic leaves through its own container, so
            // there is no remote endpoint to name and printing one would be the lie.
            let exits = state
                .zapret_exits
                .as_ref()
                .map(|status| zapret_exit_rows(status, lan_ip));
            // Three distinct states, kept distinct: not read yet, read and empty, and read with
            // rows. Collapsing the first into the second would have this window claim "no exits" on
            // a machine whose container daemon is simply stopped — which is the one reading a user
            // would act on by rebuilding something that was never broken.
            let exit_block = match (&exits, state.zapret_exits.as_ref().and_then(|status| status.guidance.as_deref())) {
                (Some(rows), _) if !rows.is_empty() => format!("\n{rows}"),
                (Some(_), Some(guidance)) => format!("\n(no exits) {guidance}"),
                (Some(_), None) => "\n(no exits)".to_owned(),
                (None, _) => "\n(exits not read — open this window again)".to_owned(),
            };
            let live = flows.iter().take(80).map(|flow| {
                let target = flow.host.as_deref().or(flow.destination.as_deref()).unwrap_or("-");
                let process = flow.process.as_deref().map_or(String::new(), |value| format!(" · {value}"));
                let rule = flow.rule.as_deref().map_or(String::new(), |value| format!(" · rule={value}"));
                format!("{:?} {:<4} {} -> {} · ↑{} ↓{}{}{}", flow.slot, flow.network.as_deref().unwrap_or("-"), flow.source.as_deref().unwrap_or("-"), target, flow.upload, flow.download, process, rule)
            }).collect::<Vec<_>>().join("\n");
            let error_line = error.as_deref().map_or(String::new(), |value| format!("\nController: {value}\n"));
            let body = format!(
                "{lan_line}\n\nRuntime slots / AUX channels:\n{}{}\n{}\nLive sing-box flows (refresh 1s):\n{}\n\nr refresh · Esc close",
                if slots.is_empty() { "(none)" } else { &slots }, exit_block, error_line, if live.is_empty() { "(none)" } else { &live }
            );
            frame.render_widget(Paragraph::new(body).block(block.title(" Active connections / live flows ")).wrap(Wrap { trim: false }), area);
        }
        ModalState::Info { body } => frame.render_widget(Paragraph::new(body.as_str()).block(block.title(" Runtime / backend info ")).wrap(Wrap { trim: false }), area),
        ModalState::ZapretAuxOnly { strategy } => {
            // The two things a refusal owes the user: why, and what to press instead. Naming the
            // strategy makes it clear the key landed on a row rather than nowhere.
            //
            // The hotkeys are named by *what they do* rather than as "the AUX hotkeys", because on a
            // strategy row they do not fill a 208x slot — they start a container exit and publish it
            // on a local port. A user who pressed Enter and is told to use a key they cannot find
            // because the wording assumed the server view is worse off than before the modal.
            frame.render_widget(
                Paragraph::new(format!(
                    "{strategy} is a zapret strategy, and a zapret exit is AUX-only: it can never be the Primary connection.\n\nThe Primary is what everything points at, so making one depend on a container would take the whole machine down with it — and `Enter` promoting an AUX member is one keystroke away (ADR-0042 decision 1).\n\nTo start or stop it, use the AUX keys on this row:\n\n  +          start it, on the next free local port\n  shift+<n>  start it, pinned to the n-th exit port\n  +          again stops it\n\nThe exit is published on a loopback port — `127.0.0.1:<port>` — and that is the address a SOCKS client is pointed at. `m` lists the running exits with their endpoints.\n\nEsc closes this message."
                ))
                .block(block.title(" A zapret strategy cannot be Primary "))
                .wrap(Wrap { trim: false }),
                area,
            );
        }
        ModalState::ZapretEngineUnavailable { message } => {
            // The one message this subsystem owes at the moment it cannot do anything: what is wrong
            // and which commands bring the ecosystem back. A table of strategies is not the place to
            // say "none of these can start", because every row looks startable.
            frame.render_widget(
                Paragraph::new(format!(
                    "{message}\n\nThe strategies are listed, but none can start until the container router is back.\n\nEnter / Esc closes this message; `z` turns the raw tier off."
                ))
                .block(block.title(" The container router is unavailable "))
                .wrap(Wrap { trim: false }),
                area,
            );
        }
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
        ModalState::ResetRuntimeConfirm { body } => frame.render_widget(
            Paragraph::new(body.as_str())
                .block(block.title(" Reset the whole runtime "))
                .wrap(Wrap { trim: false }),
            area,
        ),
        ModalState::QuitRuntime => frame.render_widget(Paragraph::new("Embedded mode owns every running plane: the sing-box processes and, when it is live, the zapret raw tier.\n\nEnter / Ctrl+S  stop runtime and quit safely\nEsc             cancel\n\nLeaving runtime behind is intentionally unavailable without a successful daemon handoff.").block(block.title(" Runtime is active ")).wrap(Wrap { trim: false }), area),
        ModalState::Error { message } => frame.render_widget(Paragraph::new(message.as_str()).block(block.title(" Error ")).wrap(Wrap { trim: false }), area),
    }
}

/// Upper bound on the terminal rows `text` needs at `width`, counting explicit newlines.
///
/// The word wrapping [`Wrap`] performs never needs more rows than a hard character wrap, so
/// `ceil(display_width / width)` per logical line is a safe (occasionally one row generous)
/// estimate. We can't call `Paragraph::line_count` here because it is gated behind ratatui's
/// `unstable-rendered-line-info` feature, which this crate does not enable.
fn wrapped_line_count(text: &str, width: u16) -> u16 {
    let width = usize::from(width).max(1);
    text.split('\n')
        .map(|line| {
            let display = unicode_width::UnicodeWidthStr::width(line);
            u16::try_from(display.div_ceil(width))
                .unwrap_or(u16::MAX)
                .max(1)
        })
        .fold(0, u16::saturating_add)
        .max(1)
}

/// The zapret exits, one row each, as the `m` window's AUX list shows them.
///
/// `AUX <local endpoint> → <strategy>`, where the endpoint is `127.0.0.1:<published port>` — the whole
/// string a user pastes into a universal SOCKS client, which is the one thing this row has to answer.
///
/// # The address that is shown, and the address that is not
///
/// An exit has no **outbound** address: its traffic leaves through its own container, so the
/// address-shaped column a *server* row carries — the remote host:port — would be a lie here. What it
/// does have is a **local listener**, and that is what this row prints. The two were once conflated
/// and the row showed only the bare port, on the reasoning that any address here would be invented;
/// the user's answer was that a bare `2081` is not something a client can be pointed at, and they are
/// right — `127.0.0.1` is not invented, it is the address the port is actually published on.
///
/// Two shapes are handled rather than assumed away. A container can carry no port label, in which
/// case there is no local endpoint to name and the row says so instead of printing the container's own
/// 1080, which is inside its netns and unreachable from the host. And a container can be stopped, in
/// which case the runtime's own status word is appended — a row that looked identical whether or not
/// the exit was running would make the list useless at exactly the moment it matters.
///
/// A third shape is *labelled* rather than hidden: an exit a measurement started is a real container
/// and belongs in a list of what is running, but it is not a channel the user established, and a row
/// that did not say so would read as one. The word is the user's, not the field's — "probe" is what
/// this code calls it internally.
fn zapret_exit_rows(status: &neko_control::ZapretExitStatus, lan_ip: Option<Ipv4Addr>) -> String {
    status
        .exits
        .iter()
        .map(|row| {
            let endpoint = row.dial_endpoint(lan_ip).unwrap_or_else(|| "—".to_owned());
            let strategy = row.strategy.clone().unwrap_or_else(|| row.name.clone());
            let note = if row.running {
                String::new()
            } else {
                format!(" · {}", row.state)
            };
            let role = if row.probe { " · test probe" } else { "" };
            format!("AUX {endpoint} → {strategy}{note}{role}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The address to print for a connection, substituting the machine's LAN address for the wildcard.
///
/// A LAN-shared runtime listener is bound on `0.0.0.0`, and `0.0.0.0:<port>` is a bind address, not
/// something a user can dial from another machine. When the LAN address is known it takes the
/// wildcard's place; when it is not, the wildcard is printed as-is rather than fabricated, because a
/// wrong address is worse than an obviously-unresolved one.
fn dialable(addr: &std::net::SocketAddr, lan_ip: Option<Ipv4Addr>) -> String {
    if addr.ip().is_unspecified()
        && let Some(ip) = lan_ip
    {
        return format!("{ip}:{}", addr.port());
    }
    addr.to_string()
}

#[cfg(test)]
mod tests {
    use super::{group_manager_rows, wrapped_line_count, zapret_exit_rows};
    use crate::state::{test_state, test_zapret_catalog};
    use std::net::Ipv4Addr;

    /// The exit rows say the local endpoint and the strategy, and nothing else.
    ///
    /// The contract the user named, pinned twice over: the row must carry the **dialable** string —
    /// `127.0.0.1:2081`, not a bare port, because a bare port is not something a client can be given —
    /// and it must not grow a *remote* address, which is the thing this list was asked not to show and
    /// the thing an exit genuinely does not have.
    #[test]
    fn an_exit_row_names_the_local_endpoint_and_the_strategy() {
        let status = neko_control::ZapretExitStatus {
            runtime: Some("docker".into()),
            daemon: true,
            image: "nekotui-zapret-exit:latest".into(),
            image_present: true,
            exits: vec![
                neko_control::ZapretExitRow {
                    name: "nekotui-zapret-exit-2081".into(),
                    host_port: Some(2081),
                    strategy: Some("alt9".into()),
                    share_lan: false,
                    running: true,
                    probe: false,
                    state: "running".into(),
                },
                neko_control::ZapretExitRow {
                    name: "nekotui-zapret-exit-2082".into(),
                    host_port: Some(2082),
                    strategy: Some("alt11".into()),
                    share_lan: false,
                    running: false,
                    probe: false,
                    state: "exited".into(),
                },
                neko_control::ZapretExitRow {
                    name: "nekotui-zapret-exit-2083".into(),
                    host_port: None,
                    strategy: Some("alt12".into()),
                    share_lan: false,
                    running: true,
                    probe: false,
                    state: "running".into(),
                },
                // A measurement's instrument. It is a real container, so it is listed — but it is
                // not a channel the user established, and the row has to say so.
                neko_control::ZapretExitRow {
                    name: "nekotui-zapret-exit-2084".into(),
                    host_port: Some(2084),
                    strategy: Some("alt13".into()),
                    share_lan: false,
                    running: true,
                    probe: true,
                    state: "running".into(),
                },
            ],
            guidance: None,
        };
        let rows = zapret_exit_rows(&status, None);
        assert_eq!(
            rows,
            "AUX 127.0.0.1:2081 → alt9\nAUX 127.0.0.1:2082 → alt11 · exited\nAUX — → alt12\n\
             AUX 127.0.0.1:2084 → alt13 · test probe"
        );
        assert!(
            !rows.contains("1080"),
            "the container's own port is unreachable from the host and must never be shown as the \
             local one"
        );
        assert!(
            !rows.contains(":443") && !rows.contains("://"),
            "the row names a loopback listener, never a remote endpoint"
        );
    }

    /// A LAN-shared exit prints the machine's real address, not the wildcard it is bound on.
    ///
    /// The container's `-p 0.0.0.0:<port>:1080` is a bind address; the string a user pastes into a
    /// client on another machine is `<lan_ip>:<port>`. This is the substitution the `m` window makes,
    /// and it is the whole reason the LAN address is displayed at the top of that window.
    #[test]
    fn a_lan_shared_exit_names_the_machines_address() {
        let status = neko_control::ZapretExitStatus {
            runtime: Some("docker".into()),
            daemon: true,
            image: "nekotui-zapret-exit:latest".into(),
            image_present: true,
            exits: vec![neko_control::ZapretExitRow {
                name: "nekotui-zapret-exit-2081".into(),
                host_port: Some(2081),
                strategy: Some("alt9".into()),
                share_lan: true,
                running: true,
                probe: false,
                state: "running".into(),
            }],
            guidance: None,
        };
        let rows = zapret_exit_rows(&status, Some(Ipv4Addr::new(192, 168, 1, 44)));
        assert_eq!(rows, "AUX 192.168.1.44:2081 → alt9");
        // Without a discovered address the loopback endpoint is printed rather than the wildcard.
        let rows = zapret_exit_rows(&status, None);
        assert_eq!(rows, "AUX 127.0.0.1:2081 → alt9");
    }

    #[test]
    fn wrapped_line_count_tracks_newlines_and_wrapping() {
        assert_eq!(wrapped_line_count("", 10), 1);
        assert_eq!(wrapped_line_count("short", 10), 1);
        // 20 display columns at width 10 needs two rows.
        assert_eq!(wrapped_line_count("12345678901234567890", 10), 2);
        // A blank separator plus a hint line is two rows.
        assert_eq!(wrapped_line_count("\nhint", 10), 2);
        // An error block contributes its own blank line and text line.
        assert_eq!(wrapped_line_count("\nhint\n\nError: nope", 80), 4);
        // Zero width must not panic; it degrades to one row per logical line.
        assert_eq!(wrapped_line_count("a\nb", 0), 2);
    }

    /// A stored group, so the offset the virtual entry introduces is visible in the rows.
    fn with_group() -> crate::state::UiState {
        let mut state = test_state();
        state.groups = vec![neko_domain::GroupSummary {
            id: neko_domain::GroupId::new(),
            name: "g0".to_owned(),
            kind: neko_domain::GroupKind::Manual,
            revision: 0,
            server_count: 0,
            zapret_strategy_count: 0,
            traffic_up_total: 0,
            traffic_down_total: 0,
            last_update_at_ms: None,
            last_error: None,
        }];
        state.status.current_group_id = state.groups.first().map(|group| group.id);
        state
    }

    /// A state with the raw tier enabled — `z` was pressed, so the virtual group exists.
    fn armed(mut state: crate::state::UiState) -> crate::state::UiState {
        state.zapret.status = neko_domain::ZapretEngineStatus::Armed;
        state.zapret_catalog = test_zapret_catalog(&[("general-alt9", false)]);
        state
    }

    /// The virtual group is a row of the `G` modal while the tier is enabled: first, typed
    /// `Zapret`, and carrying the strategy count — the report was that it was missing entirely.
    ///
    /// Position 0 is load-bearing: it is the same position `[`/`]` walks, so the cursor and Enter
    /// act on the row the user reads (`app.rs` moves `index` over this very order).
    #[test]
    fn the_virtual_group_is_a_row_of_the_modal_while_the_tier_is_enabled() {
        let state = armed(with_group());
        let rows = group_manager_rows(&state, 0);
        assert_eq!(rows.len(), 2, "one virtual row plus one stored group");
        assert!(
            rows[0].contains("Zapret · Zapret · 1 strategies · virtual"),
            "{}",
            rows[0]
        );
        assert!(rows[0].starts_with('>'), "the cursor sits on it at index 0");
        // The stored group keeps its own row, shifted down and renumbered — nothing was displaced.
        assert!(rows[1].contains(" 2. g0 · Manual"), "{}", rows[1]);
        assert!(!rows[1].contains("Zapret"));

        // The cursor moves off the virtual row without the row leaving: `index` covers both.
        let rows = group_manager_rows(&state, 1);
        assert!(rows[0].starts_with(' '), "{}", rows[0]);
        assert!(rows[1].starts_with('>'), "{}", rows[1]);
    }

    /// With the tier off the modal is exactly what it was: stored groups only, numbered from 1.
    #[test]
    fn the_modal_lists_only_stored_groups_while_the_tier_is_off() {
        let rows = group_manager_rows(&with_group(), 0);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].contains(" 1. g0 · Manual"), "{}", rows[0]);
        assert!(!rows[0].contains("virtual"));
    }

    /// A stored group with a name and a size, in the order the database returns it.
    fn named(name: &str, server_count: u32) -> neko_domain::GroupSummary {
        neko_domain::GroupSummary {
            id: neko_domain::GroupId::new(),
            name: name.to_owned(),
            kind: neko_domain::GroupKind::Manual,
            revision: 0,
            server_count,
            zapret_strategy_count: 0,
            traffic_up_total: 0,
            traffic_down_total: 0,
            last_update_at_ms: None,
            last_error: None,
        }
    }

    /// The modal lists the **walk** order, not the database's: the sort permutes the stored half, the
    /// pinned `Default` group leads it, and the virtual entry stays ahead of both.
    ///
    /// The point is the numbering: the modal prints a row's *position*, and `[`/`]` and Enter act on
    /// positions. A modal that rendered the database order would list rows the `]` key does not
    /// visit, which is the drift the shared row order exists to prevent.
    #[test]
    fn the_modal_lists_the_stored_groups_in_the_sorted_walk_order() {
        let mut state = armed(with_group());
        state.groups = vec![named("Zeta", 3), named("alpha", 10), named("Default", 1)];
        state.status.current_group_id = Some(state.groups[2].id);
        state.group_sort = crate::state::GroupSort::NameAsc;

        let rows = group_manager_rows(&state, 1);
        assert_eq!(rows.len(), 4, "the virtual row plus three stored ones");
        assert!(rows[0].contains("1. Zapret · Zapret"), "{}", rows[0]);
        // The pinned group is the first *stored* row, whatever index it holds in `groups`.
        assert!(rows[1].contains(" 2. Default · Manual"), "{}", rows[1]);
        assert!(rows[1].contains("*"), "and it is the group the table shows");
        assert!(rows[2].contains(" 3. alpha · Manual"), "{}", rows[2]);
        assert!(rows[3].contains(" 4. Zeta · Manual"), "{}", rows[3]);

        // The cursor addresses position 1, which is the second row — the numbering and the `>`
        // marker come from one list, so they cannot disagree.
        assert!(rows[0].starts_with(' '), "{}", rows[0]);
        assert!(rows[1].starts_with('>'), "{}", rows[1]);
    }

    /// The `*` marker is one question with two answers: the virtual row is current while the table
    /// shows the `Zapret` view, a stored row when its group is `current_group_id`.
    #[test]
    fn the_current_marker_follows_what_the_table_shows() {
        let mut state = armed(with_group());
        state.zapret_view = true;
        let rows = group_manager_rows(&state, 1);
        // `>` (cursor) is on the stored group, `*` (what the table shows) on the virtual one — the
        // two markers are independent, which is what lets a user tell "where I am" from "what is
        // open".
        assert!(rows[0].starts_with(" *"), "{}", rows[0]);
        assert!(rows[0].contains("1. Zapret"), "{}", rows[0]);
        // The stored group is still `current_group_id`, and the marker says so independently.
        assert!(rows[1].starts_with(">*"), "{}", rows[1]);
        assert!(rows[1].contains("2. g0"), "{}", rows[1]);

        state.zapret_view = false;
        let rows = group_manager_rows(&state, 0);
        assert!(rows[0].starts_with('>'), "{}", rows[0]);
        assert!(rows[0].contains("1. Zapret"), "{}", rows[0]);
        assert!(!rows[0].contains('*'), "{}", rows[0]);
    }
}
