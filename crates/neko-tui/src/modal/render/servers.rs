//! The server modals: add, details, edit and delete confirmation.
//!
//! One family of `ModalState` arms, moved out of `modal::render` in iteration 100 (analysis stage
//! 2d). Shared geometry and helpers come from the parent module; the body of each arm is unchanged.

use super::super::{Line, Modifier, Paragraph, Span, Style, Text, Wrap, theme};
use crate::state::{ModalState, UiState};
use ratatui::{Frame, layout::Rect, widgets::Block};

pub(crate) fn render(
    frame: &mut Frame,
    _state: &UiState,
    modal: &ModalState,
    area: Rect,
    block: Block,
    _clamped_scroll: &mut Option<u16>,
) {
    match modal {
        ModalState::AddServers { input, title, .. } => {
            // An empty `a` drew an empty box, which reads as a broken modal rather than as "waiting
            // for a paste" (iteration 93, item 5). The input already goes through the one
            // import → normalize → parse path; the body only has to say what that path accepts, so
            // this is a hint and no second mechanism (`ADR-0245`).
            let body = if input.trim().is_empty() {
                Text::from(vec![
                    Line::from(" Paste one share link, or a list with one link per line."),
                    Line::from(""),
                    Line::from(Span::styled(
                        " Links",
                        Style::default()
                            .fg(theme::BLUE)
                            .add_modifier(Modifier::BOLD),
                    )),
                    Line::from("   vless · vmess · trojan · ss · hysteria · hysteria2 · tuic"),
                    Line::from("   anytls · naive · socks · http(s) · wireguard"),
                    Line::from(
                        "   also: base64 subscription, Clash YAML, sing-box/Xray JSON, .conf file",
                    ),
                    Line::from(""),
                    Line::from(Span::styled(
                        " Keys",
                        Style::default()
                            .fg(theme::BLUE)
                            .add_modifier(Modifier::BOLD),
                    )),
                    Line::from(
                        "   Ctrl+V paste clipboard · Ctrl+Enter/F2 preview and import · Esc cancel",
                    ),
                ])
            } else {
                Text::from(input.as_str())
            };
            frame.render_widget(
                Paragraph::new(body)
                    .block(block.title(format!(" {title} · Ctrl+Enter/F2 preview · Esc cancel ")))
                    .wrap(Wrap { trim: false }),
                area,
            );
        }
        ModalState::ServerDetails {
            title,
            body,
            amnezia_conf,
            ..
        } => {
            // `C copy .conf` appears only on the node kind that has one (ADR-0206): a title that
            // promises an export the key then refuses is worse than a shorter title.
            let keys = if amnezia_conf.is_some() {
                " Y copy URI · C copy .conf · E edit · D delete · Esc close "
            } else {
                " Y copy URI · E edit · D delete · Esc close "
            };
            frame.render_widget(
                Paragraph::new(body.as_str())
                    .block(block.title(format!(" {title} ·{keys}")))
                    .wrap(Wrap { trim: false }),
                area,
            );
        }
        ModalState::EditServer { input, .. } => frame.render_widget(
            Paragraph::new(input.as_str())
                .block(
                    block.title(" Edit server · one URI/config · Ctrl+Enter/F2 save · Esc cancel "),
                )
                .wrap(Wrap { trim: false }),
            area,
        ),
        ModalState::ConfirmDelete => frame.render_widget(
            Paragraph::new("Delete cursor server? Enter confirms, Esc cancels.")
                .block(block.title(" Confirm delete ")),
            area,
        ),
        _ => {}
    }
}
