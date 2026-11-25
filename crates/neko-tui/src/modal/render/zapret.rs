//! The raw tier's two notices.
//!
//! One family of `ModalState` arms, moved out of `modal::render` in iteration 100 (analysis stage
//! 2d). Shared geometry and helpers come from the parent module; the body of each arm is unchanged.

use super::super::{Paragraph, Wrap};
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
        _ => {}
    }
}
