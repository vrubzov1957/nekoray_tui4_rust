use crate::theme;
use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::Color,
};

/// Handbook cap: decorative animation must stay at or below 12 FPS.
pub const FRAME_MS: u64 = 83;
const STAR_SHIFT_MS: u64 = 10_000;
const STAR_COHORTS: u64 = 12;
const METEOR_FIRST_MS: u64 = 600;
const METEOR_PERIOD_MS: u64 = 16_000;
const METEOR_DURATION_MS: u64 = 1_200;

pub fn animation_active(tick: u64) -> bool {
    meteor_phase(tick.saturating_mul(FRAME_MS)).is_some()
}

/// Draws only into blank cells, after normal panels have rendered. This keeps decoration out of
/// table/log text while allowing the meteor to cross the same upper-right region as the Go UI.
pub fn render(frame: &mut Frame, area: Rect, tick: u64) {
    if area.width < 60 || area.height < 18 {
        return;
    }
    let elapsed_ms = tick.saturating_mul(FRAME_MS);
    render_stars(frame, area, elapsed_ms);
    render_meteor(frame, area, elapsed_ms);
}

fn render_stars(frame: &mut Frame, area: Rect, elapsed_ms: u64) {
    let area_cells = u32::from(area.width).saturating_mul(u32::from(area.height));
    let count = usize::try_from((area_cells / 320).clamp(12, 48)).unwrap_or(12);
    let epoch = elapsed_ms / STAR_SHIFT_MS;
    for index in 0..count {
        let cohort = u64::try_from(index).unwrap_or(0) % STAR_COHORTS;
        let generation = if epoch < cohort {
            0
        } else {
            1 + (epoch - cohort) / STAR_COHORTS
        };
        let seed = mix(
            0x51a7_d057_u64
                .wrapping_add(u64::try_from(index).unwrap_or(0).wrapping_mul(0x9e37_79b9))
                .wrapping_add(generation.wrapping_mul(0x94d0_49bb)),
        );
        let x = area.x.saturating_add(
            1 + u16::try_from(seed % u64::from(area.width.saturating_sub(2).max(1))).unwrap_or(0),
        );
        let y = area.y.saturating_add(
            1 + u16::try_from(
                (seed >> 17) % u64::from(area.height.saturating_sub(2).max(1)),
            )
            .unwrap_or(0),
        );
        let (glyph, color) = match (seed >> 37) & 7 {
            0 => ("✦", theme::YELLOW),
            1 => ("✧", theme::PEACH),
            2 | 3 => ("⋆", theme::TEXT),
            _ => ("·", theme::BORDER),
        };
        paint_blank(frame, area, x, y, glyph, color);
    }
}

fn render_meteor(frame: &mut Frame, area: Rect, elapsed_ms: u64) {
    let Some((phase_num, phase_den, cycle)) = meteor_phase(elapsed_ms) else {
        return;
    };
    let seed = mix(0xc0de_7a11_u64.wrapping_add(cycle));
    let start_pct = 910u64 + seed % 71;
    let start_x = area.x.saturating_add(
        u16::try_from(u64::from(area.width.saturating_sub(1)) * start_pct / 1000)
            .unwrap_or(area.width.saturating_sub(1)),
    );
    let start_y = area.y.saturating_add(2 + u16::try_from((seed >> 11) % 3).unwrap_or(0));
    let travel_x = u64::from(area.width) * 34 / 100;
    let travel_y = u64::from(area.height) * 46 / 100;
    let head_x = start_x.saturating_sub(
        u16::try_from(travel_x.saturating_mul(phase_num) / phase_den).unwrap_or(u16::MAX),
    );
    let head_y = start_y.saturating_add(
        u16::try_from(travel_y.saturating_mul(phase_num) / phase_den).unwrap_or(0),
    );
    let trail = 24u16.saturating_add(u16::try_from((seed >> 23) % 8).unwrap_or(0));
    for offset in (0..trail).rev() {
        let x = head_x.saturating_add(offset);
        let y = head_y.saturating_sub(offset / 3);
        let glyph = if offset == 0 {
            "✦"
        } else if offset < 4 {
            "·"
        } else if offset % 3 == 0 {
            "·"
        } else {
            " "
        };
        if glyph != " " {
            paint_blank(frame, area, x, y, glyph, theme::PEACH);
        }
    }
}

/// Returns integer progress and cycle while the meteor is visible.
fn meteor_phase(elapsed_ms: u64) -> Option<(u64, u64, u64)> {
    if elapsed_ms < METEOR_FIRST_MS {
        return None;
    }
    let since_first = elapsed_ms - METEOR_FIRST_MS;
    let within = since_first % METEOR_PERIOD_MS;
    if within >= METEOR_DURATION_MS {
        return None;
    }
    Some((within, METEOR_DURATION_MS.max(1), since_first / METEOR_PERIOD_MS))
}

fn paint_blank(frame: &mut Frame, area: Rect, x: u16, y: u16, glyph: &str, color: Color) {
    let position = Position::new(x, y);
    if !area.contains(position) {
        return;
    }
    let Some(cell) = frame.buffer_mut().cell_mut(position) else {
        return;
    };
    if cell.symbol().trim().is_empty() {
        cell.set_symbol(glyph);
        cell.set_fg(color);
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
    use super::*;

    #[test]
    fn meteor_matches_reference_cadence() {
        assert!(meteor_phase(599).is_none());
        assert!(meteor_phase(600).is_some());
        assert!(meteor_phase(1_799).is_some());
        assert!(meteor_phase(1_800).is_none());
        assert!(meteor_phase(16_600).is_some());
    }

    #[test]
    fn animation_only_runs_at_high_rate_during_meteor() {
        assert!(!animation_active(0));
        assert!(animation_active(8));
        assert!(!animation_active(30));
    }

    #[test]
    fn deterministic_mix_changes_input() {
        assert_ne!(mix(1), mix(2));
        assert_eq!(mix(42), mix(42));
    }
}
