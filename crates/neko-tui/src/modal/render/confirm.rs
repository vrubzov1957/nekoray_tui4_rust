//! The cross-cutting confirmations: TUN, system proxy, mega-chain, reset, backend transition, quit and errors.
//!
//! One family of `ModalState` arms, moved out of `modal::render` in iteration 100 (analysis stage
//! 2d). Shared geometry and helpers come from the parent module; the body of each arm is unchanged.

use super::super::{Constraint, Layout, Margin, Paragraph, Wrap, wrapped_line_count};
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
        ModalState::TunAuxConfirm { title, body, hint, .. }
        | ModalState::TunAuxNeedsAux { title, body, hint, .. }
        | ModalState::TunAuxZapret { title, body, hint, .. }
        | ModalState::SystemProxyAuxConfirm { title, body, hint, .. }
        | ModalState::SystemProxyAuxNeedsAux { title, body, hint, .. }
        // The mega-chain mode's two prompts (`ADR-0243`): one warning and one confirmation, both
        // with the verdict in the contour and the keys on a pinned line.
        | ModalState::MegaWarning { title, body, hint }
        | ModalState::MegaConfirm { title, body, hint, .. } => {
            // One arm for the three, because they are one **shape** — and the shape is the one every
            // other modal in this file has: the verdict is the **border title** (`AUX TUN:
            // Confirmation`, like `Restore the snapshot?` and `Active connections / live flows`), the
            // body opens with the line that says what is being attempted, and the keys are a footer
            // pinned to the bottom (`GroupManager`, `m`).
            //
            // The heading spent one revision as a line *inside* the box, which was wrong in the way
            // that matters for a family of modals: every other window puts its subject in the
            // contour, so a heading that sat in the body read as content and made this one look like
            // a different kind of screen. The keys stay pinned — that half of the change was right,
            // and it is what separates the action from the prose.
            let inner = area.inner(Margin {
                horizontal: 1,
                vertical: 1,
            });
            if inner.width == 0 || inner.height == 0 {
                return;
            }
            let footer = format!("\n{hint}");
            let footer_height = wrapped_line_count(&footer, inner.width)
                .min(inner.height.saturating_sub(1).max(1));
            let chunks =
                Layout::vertical([Constraint::Min(1), Constraint::Length(footer_height)]).split(inner);
            frame.render_widget(block.title(title.clone()), area);
            frame.render_widget(
                Paragraph::new(body.as_str()).wrap(Wrap { trim: false }),
                chunks[0],
            );
            frame.render_widget(Paragraph::new(footer).wrap(Wrap { trim: false }), chunks[1]);
        }
        ModalState::TunAuthorization { message } => frame.render_widget(Paragraph::new(format!("{message}\n\nThe normal daemon stays unprivileged; only the privileged helper may elevate, and it is the same helper for the TUN sidecar and the system resolver.\nEsc closes this message.")).block(block.title(" Authorization required ")).wrap(Wrap { trim: false }), area),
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
        // The chain confirmation (handbook §7.5 M-1…M-3). The body was composed when the key was
        // pressed, from the snapshot the press was made against, and it is printed verbatim: this arm
        // decides nothing about chain, which is what `R8` asks of the interface. The title carries the
        // verb because the same key means enable in one state and disable in the other, and a modal
        // whose title did not say which would leave the user to infer it from the body's tense.
        ModalState::Chain(prompt) => frame.render_widget(
            Paragraph::new(format!(
                "{}\n\nEnter / Ctrl+S  {}\nEsc             cancel",
                prompt.body,
                if prompt.enable { "enable" } else { "disable" }
            ))
            .block(block.title(prompt.title))
            .wrap(Wrap { trim: false }),
            area,
        ),
        // The six intercepts (`§7.5` M-4…M-10). The last line is the one thing a value-level test
        // cannot see: which of the two shapes this modal is. A confirmation names the verb `Enter`
        // will perform; a refusal has no verb, because the daemon already refused and a button that
        // looked like a retry would promise something the interface cannot do.
        ModalState::ChainIntercept(intercept) => frame.render_widget(
            Paragraph::new(match intercept.confirm_label() {
                Some(verb) => format!(
                    "{}\n\nEnter / Ctrl+S  {verb}\nEsc             cancel",
                    intercept.body()
                ),
                None => format!("{}\n\nEnter / Esc  close", intercept.body()),
            })
            .block(block.title(intercept.title()))
            .wrap(Wrap { trim: false }),
            area,
        ),
        ModalState::DnsEnableConfirm => frame.render_widget(
            Paragraph::new(
                "This turns on the local AdGuard Home resolver and points the system resolver at it.\n\n\
                 Continue only if:\n\
                 • Docker is installed and the extra-modules subsystem has been initialised \
                 (`just net-ctr-setup` / `nekotui dns setup`).\n\
                 • You are working OUTSIDE any active tunnel, and want a little extra system protection.\n\n\
                 Warning: the program writes the system DNS setting. If NekoTUI terminates unexpectedly, \
                 that setting can remain in the network configuration, and you will have to remove it \
                 manually or restore your previous DNS servers.\n\n\
                 Enter / Ctrl+S  enable\n\
                 Esc             cancel",
            )
            .block(block.title(" Enable DNS resolver? "))
            .wrap(Wrap { trim: false }),
            area,
        ),
        // The snapshot layer's four modals (snapshot handbook §13.5). The bodies were composed by
        // `layer_view` when the key was pressed, so nothing here re-reads state — the text cannot
        // change under the cursor.
        ModalState::QuitRuntime => frame.render_widget(Paragraph::new("Embedded mode owns every running plane: the sing-box processes and, when it is live, the zapret raw tier.\n\nEnter / Ctrl+S  stop runtime and quit safely\nEsc             cancel\n\nLeaving runtime behind is intentionally unavailable without a successful daemon handoff.").block(block.title(" Runtime is active ")).wrap(Wrap { trim: false }), area),
        ModalState::Error { message } => frame.render_widget(Paragraph::new(message.as_str()).block(block.title(" Error ")).wrap(Wrap { trim: false }), area),
        // The Share modal draws itself (`HB` §9.6). The block is handed over rather than re-built so
        // that the modal's border, colours and title style are the same object every other modal gets.
        _ => {}
    }
}
