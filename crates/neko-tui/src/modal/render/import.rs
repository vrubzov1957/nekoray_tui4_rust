//! The import preview and the config-import confirmation.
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
        ModalState::ImportPreview {
            format,
            valid,
            invalid,
            duplicates,
            warnings,
            invalid_reasons,
            ..
        } => {
            let warning_text = if warnings.is_empty() {
                "none".into()
            } else {
                warnings
                    .iter()
                    .take(8)
                    .map(|x| format!("• {x}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            // A count alone cannot be acted on. The importer's reason is the difference between
            // "this file is broken" and "this file is a server installation, export a client".
            let invalid_text = if invalid_reasons.is_empty() {
                if *invalid == 0 {
                    "none".into()
                } else {
                    "no reason was reported".into()
                }
            } else {
                let shown = invalid_reasons
                    .iter()
                    .take(4)
                    .map(|x| format!("• {x}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                if invalid_reasons.len() > 4 {
                    format!(
                        "{shown}\n• … and {} more rejected entries",
                        invalid_reasons.len() - 4
                    )
                } else {
                    shown
                }
            };
            let footer = if *valid == 0 {
                "Nothing to import · Esc close"
            } else {
                "Enter applies atomically · Esc cancels"
            };
            frame.render_widget(Paragraph::new(format!(
                "Detected: {format}\nValid: {valid} · Duplicates: {duplicates} · Invalid: {invalid}\n\nRejected entries:\n{invalid_text}\n\nMapping / repair warnings:\n{warning_text}\n\n{footer}"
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
        _ => {}
    }
}
