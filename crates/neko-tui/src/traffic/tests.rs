// Tests extracted from `crates/neko-tui/src/traffic.rs` (lines 382-707) without changes.
// `use super::...` in this file still names the same parent module as before.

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
