use crate::theme;
use ratatui::{Frame, layout::Rect, style::Style, text::Span, widgets::Paragraph};

/// Lightweight decorative starfield. It renders only below the actual table rows, so imported
/// names and hot-path cells are never overwritten. Position generation is deterministic and does
/// not allocate proportional to catalog size.
pub fn render(frame: &mut Frame, area: Rect, rendered_rows: usize, tick: u64) {
    if area.width < 30 || area.height < 6 {
        return;
    }
    let table_header = 1u16;
    let first_blank = area
        .y
        .saturating_add(table_header)
        .saturating_add(u16::try_from(rendered_rows).unwrap_or(u16::MAX));
    let bottom = area.bottom().saturating_sub(1);
    if first_blank >= bottom {
        return;
    }
    let usable_height = bottom.saturating_sub(first_blank);
    let count = usize::from((area.width / 22).clamp(2, 8));
    for i in 0..count {
        let seed = mix(tick / 2 + u64::try_from(i).unwrap_or(0) * 0x9e37_79b9);
        let x_span = area.width.saturating_sub(4).max(1);
        let x = area
            .x
            .saturating_add(2)
            .saturating_add(u16::try_from(seed % u64::from(x_span)).unwrap_or(0));
        let y = first_blank.saturating_add(
            u16::try_from((seed >> 17) % u64::from(usable_height.max(1))).unwrap_or(0),
        );
        let glyph = match (seed >> 31) & 3 {
            0 => "·",
            1 => "✦",
            2 => "⋆",
            _ => "✧",
        };
        let style = if glyph == "·" {
            Style::default().fg(theme::BORDER)
        } else {
            Style::default().fg(theme::YELLOW)
        };
        frame.render_widget(
            Paragraph::new(Span::styled(glyph, style)),
            Rect {
                x,
                y,
                width: 1,
                height: 1,
            },
        );
    }
    // A slow diagonal meteor occasionally crosses only the empty tail area.
    if usable_height >= 4 && (tick / 6) % 5 == 0 {
        let phase = u16::try_from(tick % u64::from(area.width.max(1))).unwrap_or(0);
        let x = area.x.saturating_add(
            area.width
                .saturating_sub(2)
                .saturating_sub(phase.min(area.width.saturating_sub(2))),
        );
        let y = first_blank.saturating_add((phase / 5) % usable_height);
        frame.render_widget(
            Paragraph::new(Span::styled("✦", Style::default().fg(theme::PEACH))),
            Rect {
                x,
                y,
                width: 1,
                height: 1,
            },
        );
    }
}

fn mix(mut x: u64) -> u64 {
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

#[cfg(test)]
mod tests {
    use super::mix;
    #[test]
    fn deterministic_seed_changes() {
        assert_ne!(mix(1), mix(2));
        assert_eq!(mix(42), mix(42));
    }
}
