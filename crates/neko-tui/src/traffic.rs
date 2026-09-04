use crate::state::{GraphMode, TrafficHistory};
use neko_domain::TrafficPoint;
use ratatui::{
    style::Style,
    text::{Line, Span},
};
use std::collections::VecDeque;

/// Render two independently autoscaled braille traces. A braille cell has two horizontal dot
/// columns and four vertical dots, giving useful history density in the small log overlay.
pub fn render_lines(
    history: &TrafficHistory,
    mode: GraphMode,
    width: usize,
    up_style: Style,
    down_style: Style,
) -> Vec<Line<'static>> {
    if width < 8 || mode == GraphMode::Off {
        return Vec::new();
    }
    let points = history.active(mode);
    let (up, down) = samples(points, width.saturating_sub(1) * 2);
    let up_scale = smart_scale(&up);
    let down_scale = smart_scale(&down);
    let up_graph = braille(&up, width, up_scale, true);
    let down_graph = braille(&down, width, down_scale, false);
    let label = match mode {
        GraphMode::Primary => "PRIMARY",
        GraphMode::All => "ALL",
        GraphMode::Off => "",
    };
    let latest_up = points.back().map_or(0.0, |p| p.up_bps as f64);
    let latest_down = points.back().map_or(0.0, |p| p.down_bps as f64);
    vec![
        Line::from(vec![
            Span::styled(format!("↑ {:>9} ", format_rate(latest_up)), up_style),
            Span::raw(format!("{label} · auto {}", format_rate(up_scale))),
        ]),
        Line::from(Span::styled(up_graph, up_style)),
        Line::from(Span::styled(down_graph, down_style)),
        Line::from(vec![
            Span::styled(format!("↓ {:>9} ", format_rate(latest_down)), down_style),
            Span::raw(format!("auto {}", format_rate(down_scale))),
        ]),
    ]
}

fn samples(points: &VecDeque<TrafficPoint>, target: usize) -> (Vec<f64>, Vec<f64>) {
    let target = target.max(1);
    let mut up = vec![0.0; target];
    let mut down = vec![0.0; target];
    let skip = points.len().saturating_sub(target);
    let values = points.iter().skip(skip).collect::<Vec<_>>();
    let offset = target.saturating_sub(values.len());
    for (i, p) in values.into_iter().enumerate() {
        up[offset + i] = p.up_bps as f64;
        down[offset + i] = p.down_bps as f64;
    }
    (up, down)
}

fn smart_scale(values: &[f64]) -> f64 {
    let mut nonzero = values
        .iter()
        .copied()
        .filter(|v| *v > 0.0)
        .collect::<Vec<_>>();
    if nonzero.is_empty() {
        return 1024.0;
    }
    nonzero.sort_by(f64::total_cmp);
    let p95 = nonzero[((nonzero.len() - 1) * 95) / 100];
    let max = *nonzero.last().unwrap_or(&1.0);
    (p95 * 1.35).max(max * 0.60).max(1024.0)
}

fn braille(values: &[f64], width: usize, scale: f64, fill_from_bottom: bool) -> String {
    let mut masks = vec![0u8; width];
    for (dot_x, value) in values.iter().copied().enumerate() {
        let height = if value <= 0.0 {
            0
        } else {
            ((value / scale).clamp(0.0, 1.0) * 4.0).ceil() as usize
        };
        for n in 0..height.min(4) {
            let y = if fill_from_bottom { 3 - n } else { n };
            set_dot(&mut masks, dot_x, y);
        }
    }
    masks
        .into_iter()
        .map(|mask| {
            if mask == 0 {
                ' '
            } else {
                char::from_u32(0x2800 + u32::from(mask)).unwrap_or(' ')
            }
        })
        .collect()
}

fn set_dot(masks: &mut [u8], dot_x: usize, y: usize) {
    if y > 3 {
        return;
    }
    let cell = dot_x / 2;
    if cell >= masks.len() {
        return;
    }
    let right = dot_x % 2 == 1;
    let bit = match (right, y) {
        (false, 0) => 0x01,
        (false, 1) => 0x02,
        (false, 2) => 0x04,
        (false, 3) => 0x40,
        (true, 0) => 0x08,
        (true, 1) => 0x10,
        (true, 2) => 0x20,
        (true, 3) => 0x80,
        _ => 0,
    };
    masks[cell] |= bit;
}

pub fn format_rate(v: f64) -> String {
    if v < 1024.0 {
        return format!("{v:.0} B/s");
    }
    if v < 1024.0 * 1024.0 {
        return format!("{:.0} KB/s", v / 1024.0);
    }
    if v < 1024.0 * 1024.0 * 1024.0 {
        return format!("{:.1} MB/s", v / 1024.0 / 1024.0);
    }
    format!("{:.2} GB/s", v / 1024.0 / 1024.0 / 1024.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn braille_width_is_catalog_independent() {
        let values = vec![0.0, 1024.0, 4096.0, 2048.0];
        assert_eq!(braille(&values, 2, 4096.0, true).chars().count(), 2);
    }
    #[test]
    fn autoscale_has_floor() {
        assert!(smart_scale(&[1.0, 2.0]) >= 1024.0);
    }
    #[test]
    fn autoscale_resists_single_spike() {
        let mut values = vec![1024.0; 99];
        values.push(1024.0 * 1024.0);
        let scale = smart_scale(&values);
        assert!(scale < 1024.0 * 1024.0);
        assert!(scale >= 1024.0 * 1024.0 * 0.60);
    }
}
