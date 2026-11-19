use crate::state::{GraphMode, TrafficHistory};
use neko_domain::TrafficPoint;
use ratatui::{
    style::Style,
    text::{Line, Span},
};
use std::collections::VecDeque;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Presentation metadata for the Primary runtime connection shown in the graph header.
///
/// The Go reference deliberately shows the endpoint, geo and a compact group label rather than
/// doing a per-frame lookup or formatting the complete server row. The Rust UI receives the same
/// already-resolved metadata from `UiState`.
#[derive(Debug, Clone, Copy)]
pub struct ConnectionLabel<'a> {
    pub endpoint: &'a str,
    pub country: Option<&'a str>,
    pub city: Option<&'a str>,
    pub group: Option<&'a str>,
}

#[derive(Debug)]
struct TrafficWindow {
    up: Vec<f64>,
    down: Vec<f64>,
    up_peak: f64,
    down_peak: f64,
    up_scale: f64,
    down_scale: f64,
}

impl TrafficWindow {
    fn from_history(points: &VecDeque<TrafficPoint>, width: usize) -> Self {
        let (up, down) = samples(points, width.saturating_mul(2));
        let up_peak = max_value(&up);
        let down_peak = max_value(&down);
        let up_scale = smart_scale(&up);
        let down_scale = smart_scale(&down);
        Self {
            up,
            down,
            up_peak,
            down_peak,
            up_scale,
            down_scale,
        }
    }
}

/// Render the compact four-line braille graph used by the Go reference.
///
/// One terminal cell carries two time samples and four vertical dots. The `↑` / `↓` labels are
/// the maximum raw rates from exactly the same visible sample window that is sent to the braille
/// renderer. They are intentionally *not* the latest/current rate and are also not a second,
/// independently-computed axis value.
#[must_use]
pub fn render_lines(
    history: &TrafficHistory,
    mode: GraphMode,
    width: usize,
    has_aux: bool,
    connection: Option<ConnectionLabel<'_>>,
    up_style: Style,
    down_style: Style,
) -> Vec<Line<'static>> {
    if width < 8 || mode == GraphMode::Off {
        return Vec::new();
    }

    let window = TrafficWindow::from_history(history.active(mode), width);
    let up_graph = braille(&window.up, width, window.up_scale, true);
    let down_graph = braille(&window.down, width, window.down_scale, false);

    let up_label = format!("↑ {}", format_rate(window.up_peak));
    let top_right_width = width
        .saturating_sub(display_width(&up_label))
        .saturating_sub(2);
    let connection_label = connection
        .map(|parts| fit_connection_label(parts, top_right_width))
        .unwrap_or_default();

    let down_label = format!("↓ {}", format_rate(window.down_peak));
    let scope_note = match mode {
        GraphMode::Primary if has_aux => "*only primary",
        GraphMode::Aux => "*only aux",
        GraphMode::Zapret => "*only zapret",
        _ => "",
    };

    vec![
        compose_label_line(up_label, &connection_label, width, up_style),
        Line::from(Span::styled(up_graph, up_style)),
        Line::from(Span::styled(down_graph, down_style)),
        compose_label_line(down_label, scope_note, width, down_style),
    ]
}

fn samples(points: &VecDeque<TrafficPoint>, target: usize) -> (Vec<f64>, Vec<f64>) {
    let target = target.max(1);
    let mut up = vec![0.0; target];
    let mut down = vec![0.0; target];
    let available = points.len().min(target);
    let skip = points.len().saturating_sub(available);
    let offset = target.saturating_sub(available);
    for (i, p) in points.iter().skip(skip).enumerate() {
        up[offset + i] = p.up_bps as f64;
        down[offset + i] = p.down_bps as f64;
    }
    (up, down)
}

fn max_value(values: &[f64]) -> f64 {
    values.iter().copied().fold(0.0, f64::max)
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
    // Go reference: ceil(0.95*n)-1, clamped to the non-zero sample range.
    let p95_index = nonzero
        .len()
        .saturating_mul(95)
        .div_ceil(100)
        .saturating_sub(1)
        .min(nonzero.len() - 1);
    let p95 = nonzero[p95_index];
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

fn compose_label_line(left: String, right: &str, width: usize, style: Style) -> Line<'static> {
    let left = truncate_display(&left, width);
    if right.is_empty()
        || display_width(&left).saturating_add(display_width(right).saturating_add(2)) > width
    {
        return Line::from(Span::styled(left, style));
    }
    let pad = width
        .saturating_sub(display_width(&left))
        .saturating_sub(display_width(right));
    Line::from(vec![
        Span::styled(left, style),
        Span::raw(" ".repeat(pad)),
        Span::raw(right.to_owned()),
    ])
}

/// How many display cells the graph header allows a group name before it is truncated.
///
/// The header shares its line with the rate label, so the group is compacted to seven cells and the
/// reference's `(All Co…)` shape is what a user sees. Callers with a line to themselves pass `None`
/// to [`connection_designation`] and get the whole name: the compaction is a function of the space
/// available, not part of the designation.
const GROUP_CELLS: usize = 7;

/// The pieces of a connection designation, before they are joined.
#[derive(Debug)]
struct DesignationParts {
    endpoint: String,
    country: String,
    geo: String,
    group: String,
}

/// The designation a connection is named by: `endpoint [country, city] (group)`.
///
/// **One composer for every surface that names a connection.** The traffic graph's header and the `m`
/// window's `PRIMARY`/`AUX` rows answer the same question — *which server is this* — and a user
/// comparing the two must not have to work out that they are the same server under two spellings.
/// The `m` window used to print the server's UUID, which is stable and unique and names nothing a
/// user recognises.
///
/// `group_cells` bounds the group name; `None` keeps it whole. An empty endpoint yields an empty
/// designation, because a designation with no subject is not a shorter designation.
#[must_use]
pub fn connection_designation(parts: ConnectionLabel<'_>, group_cells: Option<usize>) -> String {
    let parts = designation_parts(parts, group_cells);
    // A designation with no subject is not a shorter designation: `[PL, Warsaw] (All Config)` names
    // nothing, and a caller that has no endpoint for a server must fall back to something else rather
    // than print the server's *geo* as though it were the server.
    if parts.endpoint.is_empty() {
        return String::new();
    }
    join_parts(&[&parts.endpoint, &parts.geo, &parts.group])
}

/// Split a label into the pieces both the designation and the width-fitting ladder need.
fn designation_parts(parts: ConnectionLabel<'_>, group_cells: Option<usize>) -> DesignationParts {
    let country = parts
        .country
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_uppercase)
        .unwrap_or_default();
    let city = parts.city.map(str::trim).filter(|value| !value.is_empty());
    let geo = match (country.is_empty(), city) {
        (false, Some(city)) => format!("[{country}, {city}]"),
        (false, None) => format!("[{country}]"),
        (true, _) => String::new(),
    };

    let group = parts
        .group
        .map(|value| value.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|value| !value.is_empty())
        .map(|value| match group_cells {
            Some(cells) => format!("({})", truncate_display(&value, cells)),
            None => format!("({value})"),
        })
        .unwrap_or_default();

    DesignationParts {
        endpoint: parts.endpoint.trim().to_owned(),
        country,
        geo,
        group,
    }
}

/// Fit endpoint + geo + group into the graph header using the same preference order as the Go
/// reference. Group names are compacted to seven display cells before parentheses are added.
fn fit_connection_label(parts: ConnectionLabel<'_>, width: usize) -> String {
    if width == 0 {
        return String::new();
    }

    let DesignationParts {
        endpoint,
        country,
        geo,
        group,
    } = designation_parts(parts, Some(GROUP_CELLS));
    if endpoint.is_empty() {
        return String::new();
    }

    let all = join_parts(&[&endpoint, &geo, &group]);
    if display_width(&all) <= width {
        return all;
    }

    let suffix = join_parts(&[&geo, &group]);
    let suffix_width = display_width(&suffix);
    if !suffix.is_empty() && width.saturating_sub(suffix_width).saturating_sub(1) >= 8 {
        let endpoint_width = width.saturating_sub(suffix_width).saturating_sub(1);
        return format!("{} {suffix}", truncate_display(&endpoint, endpoint_width));
    }

    if !country.is_empty() {
        let country_geo = format!("[{country}]");
        let compact_suffix = join_parts(&[&country_geo, &group]);
        let compact_width = display_width(&compact_suffix);
        if width.saturating_sub(compact_width).saturating_sub(1) >= 8 {
            let endpoint_width = width.saturating_sub(compact_width).saturating_sub(1);
            return format!(
                "{} {compact_suffix}",
                truncate_display(&endpoint, endpoint_width)
            );
        }
    }

    if !geo.is_empty() {
        let geo_width = display_width(&geo);
        if width.saturating_sub(geo_width).saturating_sub(1) >= 8 {
            let endpoint_width = width.saturating_sub(geo_width).saturating_sub(1);
            return format!("{} {geo}", truncate_display(&endpoint, endpoint_width));
        }
    }

    truncate_display(&endpoint, width)
}

fn join_parts(parts: &[&str]) -> String {
    parts
        .iter()
        .map(|part| part.trim())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn display_width(value: &str) -> usize {
    UnicodeWidthStr::width(value)
}

fn truncate_display(value: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if display_width(value) <= width {
        return value.to_owned();
    }
    if width == 1 {
        return "…".to_owned();
    }

    let content_width = width - 1;
    let mut used = 0usize;
    let mut out = String::new();
    for ch in value.chars() {
        let ch_width = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used.saturating_add(ch_width) > content_width {
            break;
        }
        out.push(ch);
        used = used.saturating_add(ch_width);
    }
    out.push('…');
    out
}

#[must_use]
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

    /// The designation is what the graph header and the `m` window share, so both shapes are pinned.
    ///
    /// The header compacts the group to seven cells because it shares its line with the rate label;
    /// the `m` window has a line to itself and must get the whole name. The *shape* — endpoint, then
    /// geo in brackets, then the group in parentheses — is the same in both, which is the point.
    #[test]
    fn the_designation_keeps_the_headers_shape_and_drops_only_its_width_budget() {
        let label = ConnectionLabel {
            endpoint: "edge.example.com",
            country: Some("pl"),
            city: Some("Warsaw"),
            group: Some("All Config Premium"),
        };
        assert_eq!(
            connection_designation(label, None),
            "edge.example.com [PL, Warsaw] (All Config Premium)"
        );
        assert_eq!(
            connection_designation(label, Some(7)),
            "edge.example.com [PL, Warsaw] (All Co…)"
        );
    }

    /// A designation with no subject is empty, not a bare `[PL] (Group)`.
    #[test]
    fn a_designation_without_an_endpoint_is_empty() {
        let label = ConnectionLabel {
            endpoint: "   ",
            country: Some("PL"),
            city: None,
            group: Some("All Config"),
        };
        assert!(connection_designation(label, None).is_empty());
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

    #[test]
    fn labels_use_visible_peak_not_latest_sample() {
        let mut history = TrafficHistory::new();
        history.push(
            neko_domain::TrafficScope::Primary,
            TrafficPoint {
                at_ms: 1_000,
                up_bps: 300 * 1024,
                down_bps: 220 * 1024,
            },
        );
        history.push(
            neko_domain::TrafficScope::Primary,
            TrafficPoint {
                at_ms: 2_000,
                up_bps: 10 * 1024,
                down_bps: 20 * 1024,
            },
        );
        // The header is a single line, so the scope note only survives when the rate label and
        // the note still leave a two-cell gap between them. `↓ 220 KB/s` is 10 cells and
        // `*only primary` is 13, so anything below 25 cells drops the note.
        let lines = render_lines(
            &history,
            GraphMode::Primary,
            32,
            true,
            None,
            Style::default(),
            Style::default(),
        );
        assert!(format!("{:?}", lines[0]).contains("300 KB/s"));
        assert!(format!("{:?}", lines[3]).contains("220 KB/s"));
        assert!(format!("{:?}", lines[3]).contains("*only primary"));
    }

    #[test]
    fn visible_peak_stays_until_the_peak_leaves_the_visible_window() {
        // One terminal cell carries two samples, so `WIDTH` cells show `WINDOW_SECONDS` samples.
        // The width has to be wide enough to render `↑ 512 KB/s` in full: a narrower graph
        // truncates the rate label and the assertion would be about truncation, not about which
        // samples the peak was taken from.
        const WIDTH: usize = 16;
        const WINDOW_SECONDS: i64 = 32;
        assert_eq!(WINDOW_SECONDS, i64::try_from(WIDTH).unwrap() * 2);

        let mut history = TrafficHistory::new();
        history.push(
            neko_domain::TrafficScope::Primary,
            TrafficPoint {
                at_ms: 1_000,
                up_bps: 512 * 1024,
                down_bps: 384 * 1024,
            },
        );
        // Fill the rest of the visible window with much smaller samples. The 512/384 KiB peak is
        // still inside that window, so the labels must keep reporting it even though it is no
        // longer the newest sample.
        for second in 2..=WINDOW_SECONDS {
            history.push(
                neko_domain::TrafficScope::Primary,
                TrafficPoint {
                    at_ms: second * 1_000,
                    up_bps: 8 * 1024,
                    down_bps: 12 * 1024,
                },
            );
        }

        let lines = render_lines(
            &history,
            GraphMode::Primary,
            WIDTH,
            false,
            None,
            Style::default(),
            Style::default(),
        );
        assert!(format!("{:?}", lines[0]).contains("512 KB/s"));
        assert!(format!("{:?}", lines[3]).contains("384 KB/s"));

        // A single further sample pushes the window past the peak, so it is no longer visible.
        history.push(
            neko_domain::TrafficScope::Primary,
            TrafficPoint {
                at_ms: (WINDOW_SECONDS + 1) * 1_000,
                up_bps: 8 * 1024,
                down_bps: 12 * 1024,
            },
        );
        let lines = render_lines(
            &history,
            GraphMode::Primary,
            WIDTH,
            false,
            None,
            Style::default(),
            Style::default(),
        );
        assert!(format!("{:?}", lines[0]).contains("8 KB/s"));
        assert!(format!("{:?}", lines[3]).contains("12 KB/s"));
    }

    #[test]
    fn duplicate_current_second_cannot_mutate_rendered_history() {
        let mut history = TrafficHistory::new();
        assert!(history.push(
            neko_domain::TrafficScope::Primary,
            TrafficPoint {
                at_ms: 1_100,
                up_bps: 128 * 1024,
                down_bps: 64 * 1024,
            },
        ));
        let before = format!(
            "{:?}",
            render_lines(
                &history,
                GraphMode::Primary,
                18,
                false,
                None,
                Style::default(),
                Style::default(),
            )
        );

        assert!(!history.push(
            neko_domain::TrafficScope::Primary,
            TrafficPoint {
                at_ms: 1_900,
                up_bps: 8 * 1024 * 1024,
                down_bps: 8 * 1024 * 1024,
            },
        ));
        let after = format!(
            "{:?}",
            render_lines(
                &history,
                GraphMode::Primary,
                18,
                false,
                None,
                Style::default(),
                Style::default(),
            )
        );
        assert_eq!(before, after);
    }

    #[test]
    fn visible_peak_excludes_offscreen_history() {
        let mut history = TrafficHistory::new();
        history.push(
            neko_domain::TrafficScope::All,
            TrafficPoint {
                at_ms: 1_000,
                up_bps: 10 * 1024 * 1024,
                down_bps: 10 * 1024 * 1024,
            },
        );
        for second in 2..=60 {
            history.push(
                neko_domain::TrafficScope::All,
                TrafficPoint {
                    at_ms: second * 1_000,
                    up_bps: 300 * 1024,
                    down_bps: 200 * 1024,
                },
            );
        }
        let lines = render_lines(
            &history,
            GraphMode::All,
            20,
            false,
            None,
            Style::default(),
            Style::default(),
        );
        assert!(format!("{:?}", lines[0]).contains("300 KB/s"));
        assert!(!format!("{:?}", lines[0]).contains("10.0 MB/s"));
    }

    #[test]
    fn every_scope_has_its_own_series_and_its_own_graph_mode() {
        // The four modes are views, and two of them can name the same byte: a sample pushed to one
        // scope must not appear in another. This is what makes `g` a selector rather than a rename.
        let mut history = TrafficHistory::new();
        for (scope, up) in [
            (neko_domain::TrafficScope::Primary, 1_000u64),
            (neko_domain::TrafficScope::Aux, 2_000),
            (neko_domain::TrafficScope::Zapret, 3_000),
            (neko_domain::TrafficScope::All, 6_000),
        ] {
            assert!(history.push(
                scope,
                TrafficPoint {
                    at_ms: 1_000,
                    up_bps: up,
                    down_bps: up,
                }
            ));
        }
        for (mode, expected) in [
            (GraphMode::Primary, 1_000),
            (GraphMode::Aux, 2_000),
            (GraphMode::Zapret, 3_000),
            (GraphMode::All, 6_000),
        ] {
            assert_eq!(history.active(mode).back().unwrap().up_bps, expected);
        }
        // The braille renderer takes the same series the mode names, so the Aux and Zapret notes
        // are attached to the graphs they describe.
        for (mode, note) in [
            (GraphMode::Aux, "*only aux"),
            (GraphMode::Zapret, "*only zapret"),
        ] {
            let lines = render_lines(
                &history,
                mode,
                32,
                false,
                None,
                Style::default(),
                Style::default(),
            );
            assert!(
                format!("{:?}", lines[3]).contains(note),
                "{mode:?} lost its scope note"
            );
        }
    }

    #[test]
    fn header_matches_reference_endpoint_geo_and_group_shape() {
        let label = fit_connection_label(
            ConnectionLabel {
                endpoint: "edge.example.com",
                country: Some("pl"),
                city: Some("Warsaw"),
                group: Some("All Config Premium"),
            },
            48,
        );
        assert!(label.contains("edge.example.com"));
        assert!(label.contains("[PL, Warsaw]"));
        assert!(label.contains("(All Co…)"));
        assert!(display_width(&label) <= 48);
    }

    #[test]
    fn header_prefers_geo_and_group_when_endpoint_must_be_trimmed() {
        let label = fit_connection_label(
            ConnectionLabel {
                endpoint: "very-long-edge-name.example.net",
                country: Some("PL"),
                city: Some("Warsaw"),
                group: Some("All Config"),
            },
            30,
        );
        assert!(display_width(&label) <= 30);
        assert!(label.contains("[PL"));
        assert!(label.contains("(All Co…)"));
    }
}
