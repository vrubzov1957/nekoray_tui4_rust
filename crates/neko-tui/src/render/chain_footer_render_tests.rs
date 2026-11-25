// Tests extracted from `crates/neko-tui/src/render.rs` (lines 2833-3425) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::{render_footer, theme};
use crate::state::{UiState, test_state};
use ratatui::{Terminal, backend::TestBackend, layout::Rect, style::Color};

const WIDTH: u16 = 200;

/// The footer's one row, its backgrounds and its foregrounds.
///
/// The colours come back as sets rather than as single cells: the footer paints its key glyphs on
/// a chip of their own, so a `(0, 0)` check would be asserting the first hint rather than the
/// property under test — which is exactly what the first draft of this test got wrong.
fn footer_line(state: &UiState) -> (String, Vec<Color>, Vec<Color>) {
    footer_line_at(state, WIDTH)
}

fn footer_line_at(state: &UiState, width: u16) -> (String, Vec<Color>, Vec<Color>) {
    let area = Rect::new(0, 0, width, 1);
    let mut terminal = Terminal::new(TestBackend::new(width, 1)).expect("a test terminal");
    terminal
        .draw(|frame| render_footer(frame, state, area))
        .expect("draw the footer");
    let buffer = terminal.backend().buffer();
    let line: String = (0..width)
        .filter_map(|x| buffer.cell((x, 0)).map(|cell| cell.symbol().to_owned()))
        .collect();
    let backgrounds = (0..width)
        .filter_map(|x| buffer.cell((x, 0)).map(|cell| cell.bg))
        .collect();
    let foregrounds = (0..width)
        .filter_map(|x| buffer.cell((x, 0)).map(|cell| cell.fg))
        .collect();
    (line, backgrounds, foregrounds)
}

/// A snapshot restore reports its **phase**, not a sweep's tally (`ADR-0245`).
///
/// `LayerRestore` shares the strip with the testers and never fills `test_progress`; the first
/// version of this renderer printed `light 0 · full 0` for it — a measurement the restore never
/// made, sitting beside its progress.
#[test]
fn a_restore_strip_prints_its_phase_and_no_zeroed_measurement() {
    use neko_domain::{OperationId, OperationKind, OperationSnapshot, OperationState};

    let mut state = test_state();
    state.status.operations = vec![OperationSnapshot {
        id: OperationId::new(),
        kind: OperationKind::LayerRestore,
        state: OperationState::Running,
        scope: None,
        completed: 3,
        total: Some(6),
        message: Some("applied".into()),
        error: None,
        test_progress: None,
    }];
    let (line, _, _) = footer_line(&state);
    assert!(line.contains("snapshot 3/6"), "{line}");
    assert!(line.contains("applied"), "{line}");
    assert!(!line.contains("light"), "no zeroed tally: {line}");
    assert!(!line.contains("full"), "no zeroed tally: {line}");
    assert!(
        line.contains("RESTORING"),
        "a restore names its own block: {line}"
    );
    assert!(
        !line.contains("TESTING"),
        "a restore alone is not testing: {line}"
    );
}

/// A latency sweep prints the compact entry, counters included, so the guard above is not
/// "never show the counters".
#[test]
fn a_sweep_prints_the_compact_counters() {
    use neko_domain::{
        OperationId, OperationKind, OperationSnapshot, OperationState, TestProgressSummary,
    };

    let mut state = test_state();
    state.status.operations = vec![OperationSnapshot {
        id: OperationId::new(),
        kind: OperationKind::LatencyTest,
        state: OperationState::Running,
        scope: Some("group:x".into()),
        completed: 4,
        total: Some(10),
        message: None,
        error: None,
        test_progress: Some(TestProgressSummary {
            reachable: 2,
            available: 1,
            ..TestProgressSummary::default()
        }),
    }];
    let (line, _, _) = footer_line(&state);
    assert!(line.contains("⏱ 4/10 (2+1)"), "{line}");
    assert!(!line.contains("light "), "the words are gone: {line}");
    assert!(!line.contains("full "), "the words are gone: {line}");
}

/// One running sweep with the counter the strip reads (`ADR-0250`).
fn tester(
    kind: neko_domain::OperationKind,
    completed: u64,
    reachable: u64,
    available: u64,
) -> neko_domain::OperationSnapshot {
    use neko_domain::{OperationId, OperationSnapshot, OperationState, TestProgressSummary};

    OperationSnapshot {
        id: OperationId::new(),
        kind,
        state: OperationState::Running,
        scope: Some("group:x".into()),
        completed,
        total: Some(133),
        message: None,
        error: None,
        test_progress: Some(TestProgressSummary {
            reachable,
            available,
            ..TestProgressSummary::default()
        }),
    }
}

/// Every tester prints the same shape — the leftmost included (`ADR-0250`).
///
/// The words ("latency", "light", "full") are the same for every sweep, so one shape with a
/// glyph, the progress and two coloured numbers says everything three full sentences would, in a
/// quarter of the width. The newest sweep is simply the leftmost entry.
#[test]
fn every_tester_prints_the_compact_form_in_the_same_shape() {
    use neko_domain::OperationKind;

    let mut state = test_state();
    // The list is oldest-first; the strip reads it newest-first.
    state.status.operations = vec![
        tester(OperationKind::SpeedTest, 7, 3, 1),
        tester(OperationKind::LatencyTest, 9, 2, 2),
        tester(OperationKind::LatencyTest, 15, 2, 4),
    ];
    let (line, _, _) = footer_line(&state);
    let trimmed = line.trim_start();
    assert!(trimmed.starts_with("TESTING   ⏱ 15/133 (2+4)"), "{line}");
    assert!(line.contains("⏱ 9/133 (2+2)"), "{line}");
    assert!(line.contains("⇅ 7/133 (3+1)"), "{line}");
    assert!(!line.contains("latency "), "no words: {line}");
    assert!(!line.contains("light "), "no words: {line}");
    assert!(!line.contains("full "), "no words: {line}");
    assert_eq!(line.matches('|').count(), 0, "no bar: {line}");
}

/// The strip names itself with a `TESTING` chip when a sweep is in it (`ADR-0250`).
///
/// Without the chip the numbers read as traffic or as a restore's phase — the strip shares the
/// footer with both. The chip is the footer's inverted-chip form (solid block, dark base text),
/// the same shape as the chain label but neutral grey, so the counters keep the only accents.
#[test]
fn the_strip_names_itself_testing_when_a_sweep_is_in_it() {
    use neko_domain::OperationKind;

    let mut state = test_state();
    state.status.operations = vec![tester(OperationKind::LatencyTest, 15, 2, 4)];
    let strip = super::footer_strip(&state.status.operations, usize::from(WIDTH)).expect("a strip");
    let badge = strip
        .spans
        .iter()
        .find(|(text, _)| text == " TESTING ")
        .map(|(_, style)| *style);
    assert_eq!(
        badge.and_then(|style| style.bg),
        Some(theme::MUTED),
        "a neutral grey chip"
    );
    assert_eq!(
        badge.and_then(|style| style.fg),
        Some(theme::BASE),
        "dark text on the chip"
    );

    let (line, _, _) = footer_line(&state);
    assert!(line.contains("TESTING"), "{line}");
    assert!(line.contains("⏱ 15/133 (2+4)"), "{line}");
}

/// A running restore gets its own `RESTORING` chip, not the tester's one (`ADR-0250`).
///
/// The phase is a transaction: it has no counters and it is not a sweep. The chip is the same
/// inverted form, in the purple the phase text already uses, so the two read as one fact.
#[test]
fn a_running_restore_gets_its_own_restoring_chip() {
    use neko_domain::{OperationId, OperationKind, OperationSnapshot, OperationState};

    let restore = OperationSnapshot {
        id: OperationId::new(),
        kind: OperationKind::LayerRestore,
        state: OperationState::Running,
        scope: None,
        completed: 3,
        total: Some(6),
        message: Some("applied".into()),
        error: None,
        test_progress: None,
    };
    let mut state = test_state();
    state.status.operations = vec![restore];
    let strip = super::footer_strip(&state.status.operations, usize::from(WIDTH)).expect("a strip");
    let chip = strip
        .spans
        .iter()
        .find(|(text, _)| text == " RESTORING ")
        .map(|(_, style)| *style);
    assert_eq!(
        chip.and_then(|style| style.bg),
        Some(theme::MUTED),
        "the same neutral grey chip as the tester's"
    );
    assert_eq!(
        chip.and_then(|style| style.fg),
        Some(theme::BASE),
        "dark text on the chip"
    );
}

/// The two chips name their own blocks; a zapret sweep in the same strip gets neither (`ADR-0250`).
#[test]
fn each_block_gets_its_chip_and_a_zapret_sweep_gets_none() {
    use neko_domain::{OperationId, OperationKind, OperationSnapshot, OperationState};

    let mut state = test_state();
    // Oldest first: the restore is older than the sweep, so the strip reads sweep, then restore.
    state.status.operations = vec![
        OperationSnapshot {
            id: OperationId::new(),
            kind: OperationKind::LayerRestore,
            state: OperationState::Running,
            scope: None,
            completed: 3,
            total: Some(6),
            message: Some("applied".into()),
            error: None,
            test_progress: None,
        },
        tester(neko_domain::OperationKind::LatencyTest, 15, 2, 4),
    ];
    let (line, _, _) = footer_line(&state);
    let testing = line.find("TESTING").expect("the tester's chip");
    let restoring = line.find("RESTORING").expect("the restore's chip");
    assert!(testing < restoring, "the chips follow the entries: {line}");
    assert!(line.contains("⏱ 15/133 (2+4)"), "{line}");
    assert!(line.contains("snapshot 3/6 · applied"), "{line}");

    let zapret = OperationSnapshot {
        id: OperationId::new(),
        kind: OperationKind::ZapretTest,
        state: OperationState::Running,
        scope: None,
        completed: 3,
        total: Some(7),
        message: Some("chosen".into()),
        error: None,
        test_progress: None,
    };
    let mut state = test_state();
    state.status.operations = vec![zapret];
    let (line, _, _) = footer_line(&state);
    assert!(line.contains("zapret 3/7 · chosen"), "{line}");
    assert!(!line.contains("TESTING"), "{line}");
    assert!(!line.contains("RESTORING"), "{line}");
}

/// The entries are separated by two spaces, so the strip reads as one line and not as a table.
#[test]
fn the_compact_entries_are_separated_by_two_spaces() {
    use neko_domain::OperationKind;

    let mut state = test_state();
    state.status.operations = vec![
        tester(OperationKind::SpeedTest, 7, 3, 1),
        tester(OperationKind::LatencyTest, 9, 2, 2),
    ];
    let (line, _, _) = footer_line(&state);
    assert!(
        line.contains("⏱ 9/133 (2+2)  ⇅ 7/133 (3+1)"),
        "two spaces between entries: {line}"
    );
}

/// The compact pair keeps its meaning's colours: the light count blue, the full count green.
#[test]
fn the_compact_counts_keep_their_meaning_colours() {
    use neko_domain::OperationKind;

    let mut state = test_state();
    // Oldest first: the latency sweep is the older one, so its compact form is what carries the
    // `(2+4)` pair under test.
    state.status.operations = vec![
        tester(OperationKind::LatencyTest, 15, 2, 4),
        tester(OperationKind::SpeedTest, 7, 3, 1),
    ];
    let strip = super::footer_strip(&state.status.operations, usize::from(WIDTH)).expect("a strip");
    let style_of = |text: &str| {
        strip
            .spans
            .iter()
            .rev()
            .find(|(candidate, _)| candidate == text)
            .map(|(_, style)| *style)
    };
    assert_eq!(
        style_of("2").and_then(|style| style.fg),
        Some(theme::BLUE),
        "the light count is blue"
    );
    assert_eq!(
        style_of("4").and_then(|style| style.fg),
        Some(theme::GREEN),
        "the full count is green"
    );
}

/// The test items stay inside three quarters of the footer, and the rest is counted (`ADR-0250`).
///
/// The budget is the terminal's, not a constant: a wide footer shows more of what is running, and
/// a narrow one shows fewer — but it always says how many it left out.
#[test]
fn the_strip_spends_three_quarters_on_tests_and_counts_the_rest() {
    use neko_domain::OperationKind;

    let mut state = test_state();
    // Twelve, not nine: a compact entry is ~13 columns, so nine still fit in three quarters of a
    // 200-column footer and the test would be asserting that the budget works by never binding.
    state.status.operations = (0..12u64)
        .map(|index| tester(OperationKind::LatencyTest, index, 2, 4))
        .collect();
    let strip = super::footer_strip(&state.status.operations, usize::from(WIDTH)).expect("a strip");
    assert!(
        strip.used <= 3 * usize::from(WIDTH) / 4,
        "the items stay inside three quarters: {}",
        strip.used
    );
    let label = strip.hidden.clone().expect("a hidden count");

    assert!(label.ends_with("tests hidden"), "{label}");
    let hidden: usize = label
        .split_whitespace()
        .next()
        .and_then(|count| count.parse().ok())
        .expect("a leading number");
    let compact = strip
        .spans
        .iter()
        .filter(|(text, _)| text.contains('⏱'))
        .count();
    assert_eq!(compact + hidden, 12, "{label}");

    let wide =
        super::footer_strip(&state.status.operations, 2 * usize::from(WIDTH)).expect("a strip");
    assert!(
        wide.hidden.is_none(),
        "a wider footer hides nothing: {:?}",
        wide.hidden
    );
}

/// The hidden count sits at the right edge, in the quarter the items do not use (`ADR-0250`).
#[test]
fn the_hidden_count_sits_at_the_right_edge() {
    use neko_domain::OperationKind;

    let mut state = test_state();
    state.status.operations = (0..9u64)
        .map(|index| tester(OperationKind::LatencyTest, index, 2, 4))
        .collect();
    let (line, _, _) = footer_line_at(&state, 100);
    assert!(line.trim_end().ends_with("tests hidden"), "{line}");
    let start = line.find("tests hidden").expect("the count is drawn");
    assert!(start > 75, "the count belongs to the right quarter: {line}");
}

/// A hidden restore or zapret sweep is not called a test (`ADR-0250`).
///
/// The word would be an invented fact of the kind `ADR-0245` removed: a restore is a phase, not a
/// sweep with a `light`/`full` pair.
#[test]
fn a_hidden_operation_that_is_not_a_tester_is_not_called_a_test() {
    use neko_domain::{OperationId, OperationKind, OperationSnapshot, OperationState};

    let restore = OperationSnapshot {
        id: OperationId::new(),
        kind: OperationKind::LayerRestore,
        state: OperationState::Running,
        scope: None,
        completed: 3,
        total: Some(6),
        message: Some("applied".into()),
        error: None,
        test_progress: None,
    };
    assert_eq!(super::hidden_label(&[&restore]), "1 hidden");
    let sweep = tester(OperationKind::LatencyTest, 4, 2, 1);
    assert_eq!(super::hidden_label(&[&sweep]), "1 test hidden");
    assert_eq!(super::hidden_label(&[&sweep, &sweep]), "2 tests hidden");
    assert_eq!(super::hidden_label(&[&sweep, &restore]), "2 hidden");
}

/// An applied chain with one AUX channel on `2082`, and the mode armed on it (`ADR-0243`).
fn armed_state() -> UiState {
    use crate::state::MegaControl;
    use neko_domain::{
        ChainSession, ChainSnapshot, DesiredRuntime, ProfileId, RuntimeConnection, SecretString,
        ServerId,
    };

    let mut state = test_state();
    state.base_port = 2080;
    let primary = ServerId::new();
    let aux = ServerId::new();
    state.runtime.chain = ChainSnapshot {
        intent: true,
        applied: true,
        primary: Some(primary),
        members: Vec::new(),
        mega: Vec::new(),
    };
    state.runtime.desired = Some(DesiredRuntime {
        generation: 2,
        profile_id: ProfileId::new(),
        socks_enabled: true,
        tun_enabled: false,
        tun_aux_port: None,
        connections: vec![RuntimeConnection {
            group_id: neko_domain::GroupId::new(),
            server_id: aux,
            profile_id: ProfileId::new(),
            socks_port: Some(2082),
            primary: false,
            share_lan: false,
            parent_port: None,
        }],
        chain: Some(ChainSession {
            port: 20_417,
            password: SecretString::new("session-secret"),
            generation: 2,
        }),
    });
    state.mega_control = Some(MegaControl { parent_port: 2082 });
    state
}

/// The armed mode is a **yellow** chip naming the channel and the way out, and the ordinary chain
/// chip is gone while it is up (`ADR-0243`).
#[test]
fn the_armed_mode_paints_one_yellow_chip_naming_its_channel() {
    let (line, backgrounds, _) = footer_line(&armed_state());
    assert!(
        line.contains("MEGA-CHAIN MANAGEMENT MODE FOR :2082 (Esc to exit)"),
        "{line}"
    );
    assert!(
        backgrounds.contains(&theme::YELLOW),
        "the mode is the one yellow chip: {backgrounds:?}"
    );
    assert!(
        !line.contains("CHAIN PENDING") && !line.contains("CHAIN ACTIVE"),
        "the ordinary chain chip yields to the mode: {line}"
    );
}

/// The mode outranks the version: when both cannot fit, the versions go and the mode stays,
/// because it explains the key the user is about to press (`ADR-0243`).
#[test]
fn the_mode_takes_the_footer_over_the_version() {
    let state = armed_state();
    let (line, _, _) = footer_line_at(&state, 70);
    assert!(line.contains("MEGA-CHAIN"), "{line}");
    assert!(
        !line.contains("sing-box"),
        "the version yields to the mode: {line}"
    );
}

/// The count names both levels (`ADR-0243`): the applied third-level chains behind the plus.
#[test]
fn the_footer_counts_the_third_level_after_the_plus() {
    use neko_domain::{ChainMegaMember, ChainMember};
    let mut state = test_state();
    let primary = neko_domain::ServerId::new();
    let aux = neko_domain::ServerId::new();
    state.runtime.chain = neko_domain::ChainSnapshot {
        intent: true,
        applied: true,
        primary: Some(primary),
        members: vec![ChainMember {
            server: aux,
            port: 2082,
        }],
        mega: vec![ChainMegaMember {
            parent: aux,
            parent_port: 2082,
            server: neko_domain::ServerId::new(),
            port: 3082,
        }],
    };
    let (line, ..) = footer_line(&state);
    assert!(line.contains("CHAIN ACTIVE (1+1)"), "{line}");
}

/// Intent off is the ordinary footer: the ordinary surface, no chain line, and **no blue block** —
/// the footer must not claim a mode the user has not asked for (`ADR-0037`). The `BLUE` *background*
/// is the signal, not the blue foreground: the ordinary key hints already print blue glyphs on
/// `SURFACE`, so a test that looked at foregrounds could not tell the two footers apart.
#[test]
fn an_off_intent_paints_the_ordinary_footer() {
    let (line, backgrounds, _) = footer_line(&test_state());
    assert!(backgrounds.contains(&theme::MANTLE), "{backgrounds:?}");
    assert!(
        !backgrounds.contains(&theme::BLUE),
        "no chain, no chain block: {backgrounds:?}"
    );
    assert!(!line.contains("CHAIN"), "{line}");
}

/// Intent on repaints the **text** and names the state in words. Both halves are asserted because
/// the colour alone is not allowed to be the signal (`ADR-0037`).
///
/// The surface deliberately does **not** change: the maintainer asked for the coloured band across
/// the footer to go, so the signal moved onto the key hints and the label, which are painted as
/// inverted blue blocks. That is the property this test exists to hold — a future edit that
/// "restores" a tinted surface, or that goes back to a plain coloured glyph, would fail it.
#[test]
fn an_on_intent_paints_the_hints_blue_and_names_the_state() {
    let mut state = test_state();
    state.runtime.chain.intent = true;
    let (line, backgrounds, _) = footer_line(&state);
    assert!(
        backgrounds.contains(&theme::BLUE),
        "the hints and the label are inverted blue blocks: {backgrounds:?}"
    );
    assert!(
        !backgrounds.iter().any(|bg| *bg != theme::MANTLE
            && *bg != theme::SURFACE
            && *bg != theme::BLUE
            && *bg != theme::BASE),
        "no coloured band across the footer: {backgrounds:?}"
    );
    assert!(
        line.contains("CHAIN PENDING"),
        "the footer names the state: {line}"
    );
    // The brackets are gone — the chip replaced them, and both together would be two ways of
    // saying "this is a badge".
    assert!(
        !line.contains('[') || !line.contains("CHAIN ["),
        "the label is a chip, not a bracketed badge: {line}"
    );
    // The key hints survive the chain line (§7.3): the mode is a fact *about* the footer, not a
    // replacement for it, and a footer that dropped the keys would leave the user with a colour
    // and no way to act on it. That the chain key is *registered* — and so appears in the footer
    // and the help screen as far as the terminal's width allows — is asserted in `input.rs`,
    // beside the binding table it is about.
    assert!(line.contains("help"), "the key hints survive: {line}");
    assert!(line.contains("sing-box"), "the version survives: {line}");
}

/// The three on-states are three different labels, and the count is the number of routes.
#[test]
fn the_footer_labels_the_three_on_states_differently() {
    let mut state = test_state();
    state.runtime.chain.intent = true;
    let (pending, ..) = footer_line(&state);
    assert!(pending.contains("CHAIN PENDING"), "{pending}");

    state.runtime.chain.applied = true;
    state.runtime.chain.primary = Some(neko_domain::ServerId::new());
    let (ready, ..) = footer_line(&state);
    assert!(ready.contains("CHAIN READY"), "{ready}");

    state.runtime.chain.members = vec![neko_domain::ChainMember {
        server: neko_domain::ServerId::new(),
        port: 2081,
    }];
    let (active, ..) = footer_line(&state);
    assert!(active.contains("CHAIN ACTIVE (1)"), "{active}");
}
