// Tests extracted from `crates/neko-tui/src/table.rs` (lines 1315-1653) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::{
    group_badge, strategy_name_cell, test_outcome_display, tier_label, zapret_degree_color,
    zapret_test_display, zapret_widths,
};
use crate::theme;
use neko_domain::{CapabilityTier, PlatformMask, TestOutcome, ZapretTestDegree};

/// One strategy row, with the two probe fields the `test` cell reads.
fn strategy(
    outcome: Option<TestOutcome>,
    degree: Option<ZapretTestDegree>,
) -> neko_domain::ZapretStrategySummary {
    neko_domain::ZapretStrategySummary {
        id: neko_domain::ZapretStrategyId::new(),
        group_id: neko_domain::GroupId::new(),
        name: "general-alt9".to_owned(),
        tier: CapabilityTier::RawRequired,
        platforms: PlatformMask::ALL,
        active: false,
        engine: neko_domain::EngineFamily::Nfqws1,
        last_test: outcome,
        last_test_at_ms: outcome.map(|_| 1),
        last_test_degree: degree,
        update_rev: 1,
    }
}

/// A degree with no group lists, for the tests that are about the numbers alone.
///
/// The colour takes the whole degree rather than two counts because its third input —
/// `partial_groups` — is the one the tester's second pass writes, and a caller that passed the
/// counts alone would be silently dropping it.
fn numbers(answered: u32, total: u32) -> ZapretTestDegree {
    ZapretTestDegree {
        answered,
        total,
        clear_groups: Vec::new(),
        partial_groups: Vec::new(),
    }
}

/// The engine badge tells a `1` strategy from a `2` one in the same cell as the name.
#[test]
fn the_name_cell_carries_the_engine_badge() {
    let mut nfqws1 = strategy(None, None);
    nfqws1.engine = neko_domain::EngineFamily::Nfqws1;
    assert_eq!(strategy_name_cell(&nfqws1), "1 general-alt9");
    let mut nfqws2 = strategy(None, None);
    nfqws2.engine = neko_domain::EngineFamily::Nfqws2;
    assert_eq!(strategy_name_cell(&nfqws2), "2 general-alt9");
}

#[test]
fn tier_labels_say_what_the_engine_needs() {
    assert_eq!(tier_label(CapabilityTier::ProxyOnly), "proxy");
    assert_eq!(tier_label(CapabilityTier::RawSupported), "raw+");
    assert_eq!(tier_label(CapabilityTier::RawRequired), "raw");
}

/// A strategy that was never probed must not read as one that answered.
#[test]
fn an_untested_strategy_says_so() {
    assert_eq!(test_outcome_display(None).0, "");
    assert_eq!(
        test_outcome_display(Some(TestOutcome::Unknown)).0,
        "untested"
    );
    assert_eq!(test_outcome_display(Some(TestOutcome::Reachable)).0, "ok");
    assert_eq!(
        test_outcome_display(Some(TestOutcome::Unreachable)).0,
        "unreachable"
    );
}

/// On a narrow terminal the name survives and the columns after it go — the same rule the
/// server table follows.
#[test]
fn the_name_survives_a_narrow_terminal() {
    // Six columns now that `platforms` is gone (ADR-0044): cursor, `c`, `#`, strategy, tier,
    // test. The name still gets the leftover, and the columns after it still collapse first.
    let narrow = zapret_widths(60);
    assert_eq!(narrow.len(), 6);
    assert_eq!(narrow[0], ratatui::layout::Constraint::Length(1));
    assert_eq!(narrow[3], ratatui::layout::Constraint::Min(6));
    assert_eq!(narrow[4], ratatui::layout::Constraint::Length(0));
    assert_eq!(narrow[5], ratatui::layout::Constraint::Length(0));
    let wide = zapret_widths(140);
    assert_eq!(wide[3], ratatui::layout::Constraint::Min(16));
}

/// The cell says how much of the endpoint set answered, and names each service's state: whole in
/// uppercase, partly in lowercase, absent when nothing of it came back.
#[test]
fn the_test_cell_shows_the_degree_and_the_services_that_answered_in_full() {
    let degree = ZapretTestDegree {
        answered: 7,
        total: 9,
        clear_groups: vec!["Discord".to_owned(), "Google".to_owned()],
        partial_groups: Vec::new(),
    };
    let (label, style) =
        zapret_test_display(&strategy(Some(TestOutcome::Unreachable), Some(degree)));
    assert_eq!(label, "7/9 D+G");
    assert_eq!(
        style.fg,
        Some(theme::BLUE),
        "7 of 9 is the partial band, whatever the verdict says"
    );

    // A service that lost one endpoint is named in lowercase, after the whole ones: the badge is
    // the claim (`D`) followed by its qualifier (`y`).
    let youtube_cut = ZapretTestDegree {
        answered: 8,
        total: 9,
        clear_groups: vec!["Discord".to_owned()],
        partial_groups: vec!["YouTube".to_owned()],
    };
    assert_eq!(
        zapret_test_display(&strategy(Some(TestOutcome::Unreachable), Some(youtube_cut))).0,
        "8/9 D+y"
    );

    // Everything answered: green, and every service is named.
    let clean = ZapretTestDegree {
        answered: 9,
        total: 9,
        clear_groups: vec![
            "Discord".to_owned(),
            "YouTube".to_owned(),
            "Google".to_owned(),
            "Cloudflare".to_owned(),
        ],
        partial_groups: Vec::new(),
    };
    let (label, style) = zapret_test_display(&strategy(Some(TestOutcome::Reachable), Some(clean)));
    assert_eq!(label, "9/9 D+Y+G+C");
    assert_eq!(style.fg, Some(theme::GREEN));
}

/// A service that answered *nothing* is in neither list, and its absence is the whole signal.
///
/// This is the case the lowercase case must not swallow: `8/9` with YouTube half-answered and
/// `8/9` with YouTube entirely cut have the same numbers, and the badge is the only thing that
/// tells them apart. If a cut group ever rendered as a lowercase initial, the badge would claim
/// YouTube was partly working when it was not.
#[test]
fn a_service_that_answered_nothing_is_named_in_neither_case() {
    let degree = ZapretTestDegree {
        answered: 8,
        total: 9,
        clear_groups: vec!["Discord".to_owned(), "Google".to_owned()],
        partial_groups: vec!["Cloudflare".to_owned()],
    };
    let (label, _) = zapret_test_display(&strategy(Some(TestOutcome::Unreachable), Some(degree)));
    assert_eq!(
        label, "8/9 D+G+c",
        "YouTube answered nothing, so it is named in neither case — and a badge that showed it \
         as `y` would be claiming half of it worked"
    );
    assert!(
        !label.contains('Y') && !label.contains('y'),
        "a group with nothing in either list must not reach the badge: {label}"
    );
}

/// The colour is a gradient over the numbers: `≤2` grey, a full house green, in between blue.
///
/// The bands are the user's rule, and the boundaries are the part worth pinning: a binary
/// green/red made `8/9` and `0/9` look the same, which hides the strategy most worth trying.
#[test]
fn the_colour_is_a_gradient_over_the_numbers() {
    assert_eq!(zapret_degree_color(&numbers(0, 9)), theme::MUTED);
    assert_eq!(zapret_degree_color(&numbers(1, 9)), theme::MUTED);
    assert_eq!(zapret_degree_color(&numbers(2, 9)), theme::MUTED);
    assert_eq!(zapret_degree_color(&numbers(3, 9)), theme::BLUE);
    assert_eq!(zapret_degree_color(&numbers(8, 9)), theme::BLUE);
    assert_eq!(zapret_degree_color(&numbers(9, 9)), theme::GREEN);
    // A degenerate set has no partial band, so only a full house is green and the floor is grey.
    assert_eq!(zapret_degree_color(&numbers(1, 1)), theme::MUTED);
    assert_eq!(zapret_degree_color(&numbers(2, 2)), theme::MUTED);
}

/// The extra measurement reaches the row in exactly two places, and they must agree: the letter
/// goes lower-case and the cell leaves green.
///
/// This is the user's own report reproduced as a test — "9/9, but it does not work". A strategy
/// that answered every endpoint over HTTP/1.1 and lost one over HTTP/2 is `9/9` by the number,
/// and the number is deliberately kept (it is the one every previous run and every database row
/// carries). What must not be kept is the *green*: green means "this works", and a group the
/// second pass lost is a group the browser breaks in. So `9/9` with `YouTube` demoted reads
/// `9/9 D+G+C+y` in blue — one cell, one claim, no contradiction.
#[test]
fn a_group_the_second_pass_lost_takes_the_cell_out_of_green() {
    let mut degree = numbers(9, 9);
    degree.clear_groups = vec![
        "Discord".to_owned(),
        "Google".to_owned(),
        "Cloudflare".to_owned(),
    ];
    assert_eq!(zapret_degree_color(&degree), theme::GREEN);

    // The demotion the runtime lands when the h2 pass disagrees: the group moves out of
    // `clear_groups` and into `partial_groups`, and the counts do not move at all.
    degree.partial_groups.push("YouTube".to_owned());
    assert_eq!(
        zapret_degree_color(&degree),
        theme::BLUE,
        "a 9/9 whose second measurement disagreed is not green"
    );

    let (label, style) = zapret_test_display(&strategy(
        Some(TestOutcome::Reachable),
        Some(degree.clone()),
    ));
    assert_eq!(
        label, "9/9 D+G+C+y",
        "the number survives; the letter drops"
    );
    assert_eq!(
        style.fg,
        Some(theme::BLUE),
        "the cell and the letter must tell the same story"
    );
}

/// A demoted group can never *promote* a row: the second pass only ever takes a group away.
///
/// The runtime only asks for the h2 pass after a full house over h1, so a strategy that missed an
/// endpoint was never asked over h2 — its `http2` list is empty and `partial_groups` is what the h1
/// counts made it. Pinned here because a colour rule that read `partial_groups` as "measured
/// something" instead of "lost something" would paint every partially-working row the same as a
/// demoted full house, which is the confusion the gradient exists to prevent.
#[test]
fn a_partial_row_is_blue_with_or_without_a_second_pass() {
    let mut degree = numbers(8, 9);
    degree.partial_groups = vec!["YouTube".to_owned()];
    assert_eq!(zapret_degree_color(&degree), theme::BLUE);
    degree.partial_groups.clear();
    assert_eq!(
        zapret_degree_color(&degree),
        theme::BLUE,
        "8/9 is blue either way — the second pass is not what makes it blue"
    );
}

/// A `≤2` result is grey in the cell, not red: two endpoints answering is the "does not work"
/// floor, and grey says "ignore this row" rather than "this row is broken".
#[test]
fn a_two_of_nine_row_is_grey() {
    let degree = ZapretTestDegree {
        answered: 2,
        total: 9,
        clear_groups: Vec::new(),
        partial_groups: Vec::new(),
    };
    let (label, style) =
        zapret_test_display(&strategy(Some(TestOutcome::Unreachable), Some(degree)));
    assert_eq!(label, "2/9");
    assert_eq!(style.fg, Some(theme::MUTED));
}

/// A row the sweep has not reached renders exactly as it did before the degree existed — the
/// verdict alone, and "untested" for a row nothing has ever probed.
#[test]
fn a_row_without_a_degree_falls_back_to_the_verdict() {
    assert_eq!(
        zapret_test_display(&strategy(Some(TestOutcome::Unknown), None)).0,
        "untested"
    );
    assert_eq!(
        zapret_test_display(&strategy(Some(TestOutcome::Unreachable), None)).0,
        "unreachable"
    );
    assert_eq!(zapret_test_display(&strategy(None, None)).0, "");
    // A zero-total degree is the same nothing, and must not render as `0/0`.
    assert_eq!(
        zapret_test_display(&strategy(
            Some(TestOutcome::Unknown),
            Some(ZapretTestDegree {
                answered: 0,
                total: 0,
                clear_groups: Vec::new(),
                partial_groups: Vec::new(),
            })
        ))
        .0,
        "untested"
    );
    // `Testing` short-circuits: a row being probed right now has no numbers to show yet.
    assert_eq!(
        zapret_test_display(&strategy(
            Some(TestOutcome::Testing),
            Some(ZapretTestDegree {
                answered: 0,
                total: 9,
                clear_groups: Vec::new(),
                partial_groups: Vec::new(),
            })
        ))
        .0,
        "testing…"
    );
}

/// The badge is initials, case carries the whole/partial distinction, and a nameless group
/// contributes nothing rather than a stray separator.
///
/// The case is *set* from the list a name came in, not inherited from how the name was spelled:
/// a `discord` in the clear list still renders `D`, because the runtime's spelling is not the
/// badge's business and a name that happened to be lower-cased would otherwise silently read as
/// "partial".
#[test]
fn the_badge_uses_initials_and_skips_a_nameless_group() {
    assert_eq!(group_badge(&[], &[]), "");
    assert_eq!(group_badge(&["YouTube".to_owned()], &[]), "Y");
    assert_eq!(group_badge(&[], &["YouTube".to_owned()]), "y");
    assert_eq!(
        group_badge(&[String::new(), "discord".to_owned()], &[]),
        "D"
    );
    // The whole services come first and the partial ones follow, joined as one run.
    assert_eq!(
        group_badge(
            &["Discord".to_owned(), "Google".to_owned()],
            &["YouTube".to_owned(), "Cloudflare".to_owned()]
        ),
        "D+G+y+c"
    );
    // A nameless entry in either list is skipped, and does not leave a separator behind it.
    assert_eq!(
        group_badge(&[String::new()], &[String::new(), "YouTube".to_owned()]),
        "y"
    );
}
