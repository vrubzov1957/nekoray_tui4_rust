//! The snapshot layer's prompts and refusals.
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
        ModalState::LayerNoSnapshot => frame.render_widget(
            Paragraph::new(crate::layer_view::no_snapshot_body())
                .block(block.title(crate::layer_view::NO_SNAPSHOT_TITLE))
                .wrap(Wrap { trim: false }),
            area,
        ),
        ModalState::LayerSaveConfirm { body } => frame.render_widget(
            Paragraph::new(body.as_str())
                .block(block.title(crate::layer_view::SAVE_CONFIRM_TITLE))
                .wrap(Wrap { trim: false }),
            area,
        ),
        ModalState::LayerRestoreConfirm { body, .. } => frame.render_widget(
            Paragraph::new(body.as_str())
                .block(block.title(crate::layer_view::RESTORE_CONFIRM_TITLE))
                .wrap(Wrap { trim: false }),
            area,
        ),
        ModalState::LayerRefused { body } => frame.render_widget(
            Paragraph::new(body.as_str())
                .block(block.title(crate::layer_view::REFUSED_TITLE))
                .wrap(Wrap { trim: false }),
            area,
        ),
        _ => {}
    }
}
