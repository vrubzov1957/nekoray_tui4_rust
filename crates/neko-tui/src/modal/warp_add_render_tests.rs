// Tests extracted from `crates/neko-tui/src/modal/mod.rs` (lines 3849-4378) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::render;
use crate::state::{ModalState, test_state};
use crate::theme;
use neko_domain::{AppliedConnection, ServerId, WarpTunnelKind};
use ratatui::{Terminal, backend::TestBackend, style::Modifier};

const WIDTH: u16 = 120;
const HEIGHT: u16 = 40;

/// A connection the applied plan reports as listening.
fn connection(addr: &str) -> AppliedConnection {
    AppliedConnection {
        server_id: ServerId::new(),
        socks_addr: addr.parse().expect("a literal address"),
        primary: true,
        share_lan: false,
    }
}

/// Render the modal and return the terminal plus its buffer text, so a test can read either.
fn draw_with(
    devices: Vec<neko_domain::WarpDeviceSummary>,
    endpoint_rows: Vec<neko_domain::WarpEndpointSummary>,
    via: Option<u16>,
    field: u8,
    section: u8,
    bottom_row: usize,
) -> (Terminal<TestBackend>, String) {
    let mut state = test_state();
    state.runtime.applied.connections =
        vec![connection("127.0.0.1:2080"), connection("127.0.0.1:2085")];
    state.modal = Some(ModalState::WarpAdd {
        source: crate::state::AcquisitionSource::Warp,
        proton: Box::new(crate::state::ProtonPanel::new()),
        transport: WarpTunnelKind::WireGuard,
        via,
        field,
        error: None,
        section,
        devices,
        device_index: 0,
        devices_loaded: true,
        endpoints: endpoint_rows,
        endpoints_for: Some("row-1".to_owned()),
        endpoint_index: 0,
        bottom_row,
        picking: false,
        busy: crate::state::WarpBusy::Idle,
        seed: 1,
        round: 0,
    });
    let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).expect("a test terminal");
    terminal
        .draw(|frame| render(frame, &mut state, None))
        .expect("draw the modal");
    let buffer = terminal.backend().buffer();
    let text = (0..HEIGHT)
        .map(|y| {
            (0..WIDTH)
                .filter_map(|x| buffer.cell((x, y)).map(|cell| cell.symbol().to_owned()))
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    (terminal, text)
}

/// A stored device with two measured rows, drawn with the panel's mode fields under the test's
/// control: the selection mode, the highlighted row, the starred row and what is in flight.
fn draw_configured(
    picking: bool,
    bottom_row: usize,
    endpoint_index: usize,
    busy: crate::state::WarpBusy,
) -> (Terminal<TestBackend>, String) {
    let mut state = test_state();
    state.status.warp_unwanted_colos = vec!["DME".to_owned()];
    state.runtime.applied.connections =
        vec![connection("127.0.0.1:2080"), connection("127.0.0.1:2085")];
    state.modal = Some(ModalState::WarpAdd {
        source: crate::state::AcquisitionSource::Warp,
        proton: Box::new(crate::state::ProtonPanel::new()),
        transport: WarpTunnelKind::WireGuard,
        via: None,
        field: 0,
        error: None,
        section: 1,
        devices: vec![existing()],
        device_index: 0,
        devices_loaded: true,
        endpoints: vec![
            endpoint_row("188.114.96.96", "ARN", 41),
            endpoint_row("8.6.112.1", "DME", 38),
        ],
        endpoints_for: Some("row-1".to_owned()),
        endpoint_index,
        bottom_row,
        picking,
        busy,
        seed: 1,
        round: 0,
    });
    let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).expect("a test terminal");
    terminal
        .draw(|frame| render(frame, &mut state, None))
        .expect("draw the modal");
    let buffer = terminal.backend().buffer();
    let text = (0..HEIGHT)
        .map(|y| {
            (0..WIDTH)
                .filter_map(|x| buffer.cell((x, y)).map(|cell| cell.symbol().to_owned()))
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    (terminal, text)
}

/// The first cell of the row containing `needle`, for a colour assertion.
fn row_cell<'a>(
    buffer: &'a ratatui::buffer::Buffer,
    text: &str,
    needle: &str,
) -> &'a ratatui::buffer::Cell {
    let area = crate::layout::centered(88, 80, ratatui::layout::Rect::new(0, 0, WIDTH, HEIGHT));
    let y = text
        .lines()
        .position(|line| line.contains(needle))
        .expect("the row is drawn") as u16;
    buffer.cell((area.x + 1, y)).expect("a painted cell")
}

/// The generate form: no device, the action row selected.
fn draw(via: Option<u16>) -> (Terminal<TestBackend>, String) {
    draw_with(Vec::new(), Vec::new(), via, 4, 0, 0)
}

fn existing() -> neko_domain::WarpDeviceSummary {
    neko_domain::WarpDeviceSummary {
        id: "row-1".to_owned(),
        name: "2de4 (WireGuard)".to_owned(),
        kind: WarpTunnelKind::WireGuard,
        device_id: "dev-2de4".to_owned(),
        created_at_ms: 0,
        last_used_at_ms: None,
    }
}

/// Both halves are always drawn, on both selections: a stored device shows its own transport and
/// `—` for via instead of hiding the rows, the action row says `Selected`, and the terms line
/// stays. Importing a `.conf` is the ordinary importer's job, so there is no source or path row.
#[test]
fn both_halves_are_drawn_for_a_new_and_a_stored_device() {
    let (_, generate) = draw(None);
    assert!(generate.contains("Transport"), "{generate}");
    assert!(generate.contains("Get Via"), "{generate}");
    assert!(generate.contains("Create device"), "{generate}");
    assert!(generate.contains("Cloudflare"), "{generate}");
    assert!(
        generate.contains("Source"),
        "the source selector is the panel's first row: {generate}"
    );
    assert!(generate.contains("WARP"), "{generate}");
    assert!(!generate.contains("Path        "), "{generate}");

    let (terminal, stored) = draw_with(vec![existing()], Vec::new(), Some(2085), 0, 0, 0);
    assert!(stored.contains("2de4 (WireGuard)"), "{stored}");
    assert!(
        stored.contains("WireGuard (xray)"),
        "the stored device's own transport is shown: {stored}"
    );
    assert!(stored.contains("Selected"), "{stored}");
    // The action row of a **stored** device is a green statement, not the blue of a pending
    // action. The cursor is on the Device row, so the row is not inverted.
    let buffer = terminal.backend().buffer();
    let area = crate::layout::centered(88, 80, ratatui::layout::Rect::new(0, 0, WIDTH, HEIGHT));
    let row = (area.y..area.bottom())
        .find(|y| {
            let text: String = (area.x..area.right())
                .filter_map(|x| buffer.cell((x, *y)).map(|cell| cell.symbol().to_owned()))
                .collect();
            text.contains(" Selected ")
        })
        .expect("the Selected action row is drawn");
    let cell = buffer.cell((area.x + 1, row)).expect("a painted cell");
    assert_eq!(
        cell.fg,
        theme::GREEN,
        "Selected is green for a stored device"
    );
    assert_ne!(cell.bg, theme::SELECTION, "and the cursor is not on it");
    assert!(
        stored.contains("Cloudflare"),
        "the terms line stays for a stored device: {stored}"
    );
    assert!(!stored.contains("Create device"), "{stored}");
    assert!(!stored.contains(":2085"), "{stored}");
}

/// The row names the live plan in the units the runtime uses — the loopback port it actually
/// bound — and the default is the em dash (`—`), not an empty field.
#[test]
fn the_via_row_names_the_live_port_and_defaults_to_direct() {
    let (_, text) = draw(Some(2085));
    assert!(text.contains("Get Via"), "{text}");
    assert!(text.contains(":2085"), "{text}");
    assert!(
        text.contains("WireGuard"),
        "the transport row names the engine that runs it: {text}"
    );

    let (_, text) = draw(None);
    assert!(text.contains("Get Via"), "{text}");
    assert!(text.contains("— (direct)"), "{text}");
}

/// The action row is the panel's inverted selection: the cursor's background as a block, the
/// text colour for the word. The property is asserted on the **cells of the word**, because a
/// style on a `Span` that the widget never paints would still pass a string comparison.
#[test]
fn the_create_row_is_an_inverted_chip() {
    let (terminal, text) = draw(None);
    let buffer = terminal.backend().buffer();
    let y = (0..HEIGHT)
        .find(|y| {
            let row: String = (0..WIDTH)
                .filter_map(|x| buffer.cell((x, *y)).map(|cell| cell.symbol().to_owned()))
                .collect();
            row.contains("Create")
        })
        .expect("the create row is drawn");
    let row: String = (0..WIDTH)
        .filter_map(|x| buffer.cell((x, y)).map(|cell| cell.symbol().to_owned()))
        .collect();
    let x = u16::try_from(
        row[..row.find("Create").expect("the word is on the row")]
            .chars()
            .count(),
    )
    .expect("the row is inside the test terminal");
    for offset in 0..u16::try_from(" Create device ".len()).expect("a literal width") {
        let cell = buffer
            .cell((x - 1 + offset, y))
            .expect("the chip's cells are painted");
        assert_eq!(cell.bg, theme::SELECTION, "the chip is a solid block");
        assert_eq!(cell.fg, theme::TEXT, "and its text is the base colour");
        assert!(
            cell.modifier.contains(Modifier::BOLD),
            "the active chip is bold, like `CHAIN ACTIVE`"
        );
    }
    assert!(text.contains("Create device"), "{text}");
}

/// The endpoint table keeps its headings with no rows at all, and the Scan chip sits above them:
/// the panel was asking for `n` in a footer line, which is not a control.
#[test]
fn an_empty_endpoint_table_still_shows_its_headings_and_the_scan_chip() {
    let (_, text) = draw_with(vec![existing()], Vec::new(), None, 0, 1, 0);
    assert!(text.contains("[n] Scan"), "{text}");
    assert!(text.contains("open the list with Select node"), "{text}");
    assert!(text.contains("[s] Select node"), "{text}");
    for heading in ["endpoint", "colo", "ping"] {
        assert!(
            text.contains(heading),
            "the `{heading}` heading is drawn before any row exists: {text}"
        );
    }
}

fn endpoint_row(address: &str, colo: &str, latency: u32) -> neko_domain::WarpEndpointSummary {
    neko_domain::WarpEndpointSummary {
        address: address.to_owned(),
        port: 2408,
        colo: Some(colo.to_owned()),
        latency_ms: Some(latency),
        measured_at_ms: 0,
    }
}

/// Scan and Create are cursor rows, not footer shortcuts. Scan is blue and Create is grey until
/// **both** halves exist; with a device and a measured endpoint Create turns blue, and the cursor
/// inverts either one. The footer keeps only the keys without a row (`r`, `Esc`) and the hints
/// are separated from `Selected`/Create by a blank line.
#[test]
fn the_scan_and_create_rows_are_selectable_buttons() {
    let (terminal, text) = draw_with(vec![existing()], Vec::new(), None, 0, 1, 0);
    assert!(text.contains("[n] Scan"), "{text}");
    assert!(text.contains("[y] Create WARP-node"), "{text}");
    assert!(
        text.contains("[r] erase list and rescan   [Esc] close"),
        "the footer names only the keys without a button: {text}"
    );
    assert!(!text.contains("[n] scan"), "{text}");
    assert!(!text.contains("[y] accept"), "{text}");

    let buffer = terminal.backend().buffer();
    let area = crate::layout::centered(88, 80, ratatui::layout::Rect::new(0, 0, WIDTH, HEIGHT));
    let row_of = |needle: &str| {
        (area.y..area.bottom()).find(|y| {
            let row: String = (area.x..area.right())
                .filter_map(|x| buffer.cell((x, *y)).map(|cell| cell.symbol().to_owned()))
                .collect();
            row.contains(needle)
        })
    };
    let scan = row_of("[n] Scan").expect("the Scan row is drawn");
    let scan_cell = buffer.cell((area.x + 1, scan)).expect("a painted cell");
    assert_eq!(scan_cell.bg, theme::SELECTION, "the cursor is on Scan");
    let create = row_of("[y] Create").expect("the Create row is drawn");
    let create_cell = buffer.cell((area.x + 1, create)).expect("a painted cell");
    assert_ne!(create_cell.bg, theme::SELECTION, "and not on Create");
    assert_eq!(
        create_cell.fg,
        theme::MUTED,
        "with no measured endpoint Create is grey, not blue"
    );

    let (terminal, _) = draw_with(
        vec![existing()],
        vec![endpoint_row("188.114.96.96", "ARN", 41)],
        None,
        0,
        1,
        0,
    );
    let buffer = terminal.backend().buffer();
    let create = row_of("[y] Create").expect("the Create row is drawn");
    let create_cell = buffer.cell((area.x + 1, create)).expect("a painted cell");
    assert_eq!(
        create_cell.fg,
        theme::BLUE,
        "a device plus a measured endpoint makes Create available"
    );

    let (terminal, _) = draw_with(
        vec![existing()],
        vec![endpoint_row("188.114.96.96", "ARN", 41)],
        None,
        0,
        1,
        2,
    );
    let buffer = terminal.backend().buffer();
    let create = row_of("[y] Create").expect("the Create row is still drawn");
    let create_cell = buffer.cell((area.x + 1, create)).expect("a painted cell");
    assert_eq!(
        create_cell.bg,
        theme::SELECTION,
        "the cursor can reach Create"
    );
}

/// A batch takes seconds, so the `Scan` row counts them in dots and the hint under it is muted —
/// the panel has no way to show progress otherwise.
#[test]
fn the_scan_row_cycles_dots_and_its_hint_is_muted() {
    use super::scan_dots;
    use std::time::{Duration, Instant};

    assert_eq!(scan_dots(Duration::from_millis(0)), ".");
    assert_eq!(scan_dots(Duration::from_millis(400)), "..");
    assert_eq!(scan_dots(Duration::from_millis(800)), "...");
    assert_eq!(scan_dots(Duration::from_millis(1_200)), ".");

    let (terminal, text) = draw_configured(
        false,
        0,
        0,
        crate::state::WarpBusy::Scanning {
            scanned: 0,
            budget: 20,
            started: Instant::now() - Duration::from_millis(900),
        },
    );
    assert!(
        text.contains("[n] Scan ..."),
        "the dots say it is running: {text}"
    );
    assert!(
        text.contains("measure a small batch"),
        "the hint stays on screen: {text}"
    );
    let hint = row_cell(terminal.backend().buffer(), &text, "measure a small batch");
    assert_eq!(hint.fg, theme::MUTED, "the hint is a note, not a value");
    assert_ne!(hint.fg, theme::TEXT);
}

/// The chosen pair is a note on the button, not a `Selected:` row, and the footer keeps only the
/// keys without a button.
#[test]
fn the_create_button_carries_the_chosen_pair() {
    let (_, text) = draw_configured(false, 2, 0, crate::state::WarpBusy::Idle);
    assert!(
        text.contains("[y] Create WARP-node  [2de4 (WireGuard) + 188.114.96.96:2408]"),
        "the pair is the button's note: {text}"
    );
    assert!(
        !text.contains("Selected:"),
        "the extra line is gone: {text}"
    );

    let (_, text) = draw_configured(false, 2, 1, crate::state::WarpBusy::Idle);
    assert!(
        text.contains("[2de4 (WireGuard) + 8.6.112.1:2408]"),
        "the note follows the star: {text}"
    );

    // A half that is not chosen is a `?` in its place, so the note says what is missing instead
    // of disappearing when the form is incomplete.
    let (_, text) = draw_with(Vec::new(), Vec::new(), None, 3, 0, 0);
    assert!(text.contains("[y] Create WARP-node  [? + ?]"), "{text}");
    let (terminal, text) = draw_with(vec![existing()], Vec::new(), None, 0, 1, 2);
    assert!(
        text.contains("[y] Create WARP-node  [2de4 (WireGuard) + ?]"),
        "{text}"
    );
    let create = row_cell(terminal.backend().buffer(), &text, "[y] Create");
    assert_eq!(
        create.fg,
        theme::MUTED,
        "a node without an endpoint cannot be created, so the button stays grey"
    );
}

/// `Select node` is a row above the table; in the selection mode the same row becomes the mode's
/// instructions, and no other row is highlighted except the one the cursor is on.
#[test]
fn the_select_row_opens_the_list_and_then_becomes_its_hint() {
    let (terminal, text) = draw_configured(false, 1, 0, crate::state::WarpBusy::Idle);
    assert!(text.contains("[s] Select node"), "{text}");
    let idle = row_cell(terminal.backend().buffer(), &text, "[s] Select node");
    assert_eq!(idle.bg, theme::SELECTION, "the cursor is on Select node");

    let (terminal, text) = draw_configured(true, 1, 0, crate::state::WarpBusy::Idle);
    assert!(
        text.contains("[Enter] chooses the highlighted node"),
        "{text}"
    );
    assert!(text.contains("[Esc] leaves the list"), "{text}");
    assert!(!text.contains("[s] Select node"), "{text}");
    let mode = row_cell(terminal.backend().buffer(), &text, "[Enter] chooses");
    assert_eq!(mode.fg, theme::YELLOW, "the mode says it is on");
    // The star is still on row 1 while the cursor is on row 2: walking is not choosing.
    assert!(
        text.lines()
            .any(|line| line.contains("188.114.96.96") && line.contains('*')),
        "the star stays where Enter left it: {text}"
    );
}

/// The selector is a **row**, not a chip: the inverted background reaches the panel's inner edge,
/// and an unwanted colo stays red on a row the cursor is not on (`ADR-0217`, `ADR-0218`).
#[test]
fn the_selected_endpoint_row_is_highlighted_to_the_panel_edge() {
    let mut state = test_state();
    state.status.warp_unwanted_colos = vec!["DME".to_owned()];
    state.modal = Some(ModalState::WarpAdd {
        source: crate::state::AcquisitionSource::Warp,
        proton: Box::new(crate::state::ProtonPanel::new()),
        transport: WarpTunnelKind::WireGuard,
        via: None,
        field: 0,
        error: None,
        section: 1,
        devices: vec![neko_domain::WarpDeviceSummary {
            id: "row-1".to_owned(),
            name: "2de4 (WireGuard)".to_owned(),
            kind: WarpTunnelKind::WireGuard,
            device_id: "dev-2de4".to_owned(),
            created_at_ms: 0,
            last_used_at_ms: None,
        }],
        device_index: 0,
        devices_loaded: true,
        endpoints: vec![
            neko_domain::WarpEndpointSummary {
                address: "188.114.96.96".to_owned(),
                port: 2408,
                colo: Some("ARN".to_owned()),
                latency_ms: Some(41),
                measured_at_ms: 0,
            },
            neko_domain::WarpEndpointSummary {
                address: "8.6.112.1".to_owned(),
                port: 2408,
                colo: Some("DME".to_owned()),
                latency_ms: Some(38),
                measured_at_ms: 0,
            },
        ],
        endpoints_for: Some("row-1".to_owned()),
        endpoint_index: 0,
        // In the selection mode this is the index of the highlighted **row**, not a button.
        bottom_row: 0,
        picking: true,
        busy: crate::state::WarpBusy::Idle,
        seed: 1,
        round: 0,
    });
    let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).expect("a test terminal");
    terminal
        .draw(|frame| render(frame, &mut state, None))
        .expect("draw the modal");
    let buffer = terminal.backend().buffer();
    let area = crate::layout::centered(88, 80, ratatui::layout::Rect::new(0, 0, WIDTH, HEIGHT));
    let row_of = |needle: &str| {
        (area.y..area.bottom()).find(|y| {
            let row: String = (area.x..area.right())
                .filter_map(|x| buffer.cell((x, *y)).map(|cell| cell.symbol().to_owned()))
                .collect();
            row.contains(needle)
        })
    };
    let selected = row_of("188.114.96.96").expect("the selected row is drawn");
    let edge = buffer
        .cell((area.right() - 2, selected))
        .expect("the last inner cell is painted");
    assert_eq!(
        edge.bg,
        theme::SELECTION,
        "the highlight has to reach the panel's inner edge"
    );

    let other = row_of("8.6.112.1").expect("the unselected row is drawn");
    let mut saw_red = false;
    for x in area.x..area.right() {
        let cell = buffer.cell((x, other)).expect("a painted cell");
        if cell.symbol() == "D" && cell.fg == theme::RED {
            saw_red = true;
        }
    }
    assert!(
        saw_red,
        "an unwanted colo on a row without the cursor is red"
    );
}

/// The Proton half is the same modal with the source switched: one horizontal form over the
/// account and the official catalogue, no WARP endpoint table, and the node still lands in the
/// WARP group. `←`/`→` is the selector, so the rows read as values, not as text fields.
#[test]
fn the_proton_half_is_a_horizontal_catalogue_form() {
    let mut proton = crate::state::ProtonPanel::new();
    proton.loaded = true;
    proton.account = Some(neko_domain::ProtonAccountSummary {
        plan: "free".to_owned(),
        max_connect: 2,
        data_limit: None,
        cert_mode: "session".to_owned(),
        cert_expires_at: Some(1_830_297_600),
        refresh_at: None,
        device_name: "nekotui".to_owned(),
    });
    proton.catalog = Some(neko_domain::ProtonCatalog {
        fetched_at_ms: 1,
        servers: vec![neko_domain::ProtonServerSummary {
            id: "logical:198.51.100.1".to_owned(),
            name: "NL-FREE#285".to_owned(),
            country: "NL".to_owned(),
            city: None,
            tier: 0,
            load: 12,
            score: 0.5,
            entry_ip: "198.51.100.1".to_owned(),
            exit_ip: "198.51.100.2".to_owned(),
            public_key: "AAAA".to_owned(),
            status: 1,
        }],
    });
    proton.clamp();

    let mut state = test_state();
    state.modal = Some(ModalState::WarpAdd {
        source: crate::state::AcquisitionSource::Proton,
        proton: Box::new(proton),
        transport: WarpTunnelKind::WireGuard,
        via: None,
        field: 2,
        error: None,
        section: 0,
        devices: Vec::new(),
        device_index: 0,
        devices_loaded: true,
        endpoints: Vec::new(),
        endpoints_for: None,
        endpoint_index: 0,
        bottom_row: 0,
        picking: false,
        busy: crate::state::WarpBusy::Idle,
        seed: 1,
        round: 0,
    });
    let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).expect("a test terminal");
    terminal
        .draw(|frame| render(frame, &mut state, None))
        .expect("draw the modal");
    let buffer = terminal.backend().buffer();
    let text = (0..HEIGHT)
        .map(|y| {
            (0..WIDTH)
                .filter_map(|x| buffer.cell((x, y)).map(|cell| cell.symbol().to_owned()))
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");

    for row in [
        "Source",
        "ProtonVPN (free)",
        "Account",
        "free · cert to 2028-01-01 · 2 conn · session",
        "Via",
        "— (direct)",
        "Country",
        "NL",
        "Server",
        "NL-FREE#285 · 198.51.100.1",
        "Port",
        "51820 (UDP)",
        "Create node",
        "catalogue: 1 free servers in 1 countries",
        "the node is an ordinary WireGuard row in the WARP group",
    ] {
        assert!(text.contains(row), "the row `{row}` is drawn: {text}");
    }
    for absent in ["Transport", "Get Via", "Cloudflare", "[n] Scan"] {
        assert!(
            !text.contains(absent),
            "the WARP endpoint half is not drawn for Proton: {absent} in {text}"
        );
    }
    // The source row is the cursor's first stop, and `field = 2` lands on Via, so the two value
    // rows around it are not inverted while Via is.
    let area = crate::layout::centered(88, 80, ratatui::layout::Rect::new(0, 0, WIDTH, HEIGHT));
    let row_y = |needle: &str| {
        (area.y..area.bottom()).find(|y| {
            let row: String = (area.x..area.right())
                .filter_map(|x| buffer.cell((x, *y)).map(|cell| cell.symbol().to_owned()))
                .collect();
            row.contains(needle)
        })
    };
    let via = row_y("Via").expect("the Via row is drawn");
    let source = row_y("Source").expect("the Source row is drawn");
    assert_eq!(
        buffer.cell((area.x + 1, via)).expect("a painted cell").bg,
        theme::SELECTION,
        "the cursor is on the row that is selected"
    );
    assert_ne!(
        buffer
            .cell((area.x + 1, source))
            .expect("a painted cell")
            .bg,
        theme::SELECTION,
        "and not on the source row"
    );
}
