// Tests extracted from `crates/neko-tui/src/table.rs` (lines 895-1313) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::{
    address_cell, chain_marker, colo_cell, protocol_badge, responsive_widths,
    service_badge_display, session_colo, stable_table_display_name, stable_table_name,
    test_result_display, visible_projection_range, zapret_widths,
};
use crate::theme;
use neko_domain::{
    GroupId, ProtocolKind, RequiredBackend, ServerId, ServerLive, ServerSummary, TestStatus,
    ZapretTestDegree,
};
use std::sync::Arc;

#[test]
fn virtual_rows_are_bounded_by_viewport_not_catalog() {
    let at_10k = visible_projection_range(10_000, 5_000, 82);
    let at_100k = visible_projection_range(100_000, 50_000, 82);
    assert_eq!(at_10k.len(), 80);
    assert_eq!(at_100k.len(), 80);
    assert_eq!(at_100k.start, 50_000);
}

/// The badge is letters only, and the one thing it cannot say with a letter — "measured, nothing
/// answered" — stays a count. The three states must be distinguishable, because an empty cell
/// already means "never measured".
#[test]
fn the_service_badge_separates_whole_partial_zero_and_unmeasured() {
    let degree = ZapretTestDegree {
        answered: 8,
        total: 9,
        clear_groups: vec!["Discord".into(), "Google".into(), "Cloudflare".into()],
        partial_groups: vec!["YouTube".into()],
    };
    assert_eq!(service_badge_display(Some(&degree)).0, "D+G+C+y");

    let nothing = ZapretTestDegree {
        answered: 0,
        total: 9,
        clear_groups: Vec::new(),
        partial_groups: Vec::new(),
    };
    assert_eq!(service_badge_display(Some(&nothing)).0, "0/9");

    assert_eq!(service_badge_display(None).0, "");
}

/// The `colo` column belongs to the WARP group; the `svc` column is a separate compile-time
/// mode, off in this build. Turning the mode on inserts the badge without disturbing `colo`, and
/// an ordinary group's table is unchanged down to the constraint list (`ADR-0223`).
#[test]
fn the_service_and_colo_columns_exist_only_when_the_group_asks_for_them() {
    assert!(
        !neko_domain::WARP_SERVICE_SUITE_ENABLED,
        "the service suite is compiled out in this build"
    );
    assert_eq!(responsive_widths(120, false, false).len(), 9);
    assert_eq!(responsive_widths(120, true, false).len(), 10);
    assert_eq!(
        responsive_widths(120, true, false)[7],
        ratatui::layout::Constraint::Length(4),
        "with the suite compiled out, `colo` takes the slot it used to follow"
    );
    // The enabled shape stays testable even though this build does not use it.
    assert_eq!(responsive_widths(120, true, true).len(), 11);
    assert_eq!(
        responsive_widths(120, true, true)[7],
        ratatui::layout::Constraint::Length(7),
        "the badge sits between `name` (6) and `colo` (8)"
    );
    assert_eq!(
        responsive_widths(120, true, true)[8],
        ratatui::layout::Constraint::Length(4),
        "`colo` sits between `svc` (7) and `test result` (9)"
    );
}

/// A row number is allowed five cells, because the catalogue is documented to hold 50 000+
/// servers and a four-cell column truncated every number above 9 999.
#[test]
fn the_row_number_column_fits_five_digits() {
    assert_eq!(
        responsive_widths(120, false, false)[3],
        ratatui::layout::Constraint::Length(5),
        "the server table's `#` column"
    );
    assert_eq!(
        zapret_widths(120)[2],
        ratatui::layout::Constraint::Length(5),
        "the zapret table's `#` column"
    );
}

/// A code the configuration calls undesirable is red; a wanted one inherits the row's colour, so
/// the cursor and the applied-green row still read as themselves.
#[test]
fn an_unwanted_colo_is_red_and_a_wanted_one_is_not_painted_here() {
    let (code, style) = colo_cell(Some("DME"), true);
    assert_eq!(code, "DME");
    assert_eq!(style.fg, Some(theme::RED));

    let (code, style) = colo_cell(Some("ARN"), false);
    assert_eq!(code, "ARN");
    assert_eq!(style.fg, None, "a wanted code keeps the row's own colour");

    let (code, _) = colo_cell(None, false);
    assert_eq!(
        code, "—",
        "measured without an answer is an em dash, not a blank"
    );
}

/// The live overlay outranks the persisted measurement, and a trace with no `colo` does not
/// erase what the last measurement knew (`ADR-0219`).
#[test]
fn a_live_colo_outranks_the_measured_one_and_an_empty_trace_does_not_erase_it() {
    let id = ServerId::new();
    let live = ServerLive {
        server_id: id,
        via: "wg:162.159.195.200:5956".into(),
        colo: Some("DME".into()),
    };
    assert_eq!(session_colo(Some("ARN"), Some(&live)), (Some("DME"), true));

    let no_colo = ServerLive {
        server_id: id,
        via: "h2".into(),
        colo: None,
    };
    assert_eq!(
        session_colo(Some("ARN"), Some(&no_colo)),
        (Some("ARN"), false),
        "an admission trace without a colo is not a measurement"
    );
    assert_eq!(session_colo(Some("ARN"), None), (Some("ARN"), false));
}

/// The address cell names the endpoint the session actually dialled, and marks it only when it
/// differs from the saved one. MASQUE has no endpoint in its label, so it keeps the saved value.
#[test]
fn a_live_wireguard_endpoint_replaces_the_saved_address_with_a_marker() {
    let mut summary = badge_row(ProtocolKind::Wg, RequiredBackend::Xray);
    summary.address = Arc::from("162.159.192.10");
    summary.port = 2408;
    let moved = ServerLive {
        server_id: summary.id,
        via: "wg:162.159.195.200:5956".into(),
        colo: Some("DME".into()),
    };
    assert_eq!(
        address_cell(&summary, Some(&moved)),
        "162.159.195.200:5956~"
    );

    let same = ServerLive {
        server_id: summary.id,
        via: "wg:162.159.192.10:2408".into(),
        colo: Some("ARN".into()),
    };
    assert_eq!(
        address_cell(&summary, Some(&same)),
        "162.159.192.10:2408",
        "an unchanged endpoint is byte-for-byte what it was"
    );

    let masque = ServerLive {
        server_id: summary.id,
        via: "h2".into(),
        colo: Some("DME".into()),
    };
    assert_eq!(address_cell(&summary, Some(&masque)), "162.159.192.10:2408");
    assert_eq!(address_cell(&summary, None), "162.159.192.10:2408");
}

#[test]
fn stable_names_do_not_depend_on_emoji_width() {
    assert_eq!(
        stable_table_name("🇩🇪 Germany | 🌐 | [BL]"),
        "[DE] Germany | [BL]"
    );
    assert_eq!(
        stable_table_name("👨‍💻 Dev Server ⚡ fast"),
        "Dev Server fast"
    );
    assert_eq!(
        stable_table_name("🇸🇦 node مرحبا \u{202e}hidden"),
        "[SA] node hidden"
    );
    assert_eq!(stable_table_name("🌐⚡"), "-");
}

#[test]
fn geo_suffix_is_rendered_without_mutating_the_stored_name() {
    assert_eq!(
        stable_table_display_name("GB SHADOWSOCKS", Some("nl"), Some("Amsterdam")),
        "GB SHADOWSOCKS [NL, Amsterdam]"
    );
    assert_eq!(
        stable_table_display_name("PL node", Some("pl"), None),
        "PL node [PL]"
    );
    assert_eq!(
        stable_table_display_name("plain", None, Some("ignored")),
        "plain"
    );
}

fn badge_row(protocol: ProtocolKind, backend: RequiredBackend) -> ServerSummary {
    ServerSummary {
        id: ServerId::new(),
        group_id: GroupId::new(),
        protocol,
        required_backend: backend,
        address: Arc::from("example.com"),
        port: 443,
        name: Arc::from("node"),
        geo_country_code: None,
        geo_city: None,
        test_status: TestStatus::Unknown,
        latency_ms: None,
        speed_down_mbps: None,
        speed_up_mbps: None,
        traffic_up_total: 0,
        traffic_down_total: 0,
        sort_order: 0,
        search_key: Arc::from("node"),
        update_rev: 1,
        measured_via_chain: false,
        unencrypted: false,
        test_degree: None,
        colo: None,
    }
}

/// The suffix names the **stored** engine, and it is the whole answer: the same VLESS row reads
/// `x` or `lx` depending on what the database says, never on what the classifier would say today
/// (`ADR-0213`). That is what makes the badge honest after migration 26 — it moved the stored
/// value, so the badge followed.
#[test]
fn the_engine_suffix_is_the_stored_backend() {
    assert_eq!(
        protocol_badge(&badge_row(ProtocolKind::Vless, RequiredBackend::Xray)),
        "VLESSx"
    );
    assert_eq!(
        protocol_badge(&badge_row(ProtocolKind::Vless, RequiredBackend::SingBoxLx)),
        "VLESSlx"
    );
    assert_eq!(
        protocol_badge(&badge_row(ProtocolKind::Vless, RequiredBackend::SingBox)),
        "VLESS"
    );
}

/// `WGx` and `MASQUEx` are **composed** badges: the protocol is `WG`/`MASQUE`, and `x` is the
/// engine suffix every Xray-backed node gets. WARP's engine is fixed by the job, not by
/// `required_backend`, so the stored value must never relabel the badge — neither to an `lx`
/// pair the product does not have, nor to a doubled `WGxx`.
#[test]
fn wg_and_masque_are_wireguard_and_masque_over_xray() {
    for (protocol, badge) in [(ProtocolKind::Wg, "WGx"), (ProtocolKind::Masque, "MASQUEx")] {
        // A real WARP row stores `SingBox`: no sidecar is selected from that field.
        assert_eq!(
            protocol_badge(&badge_row(protocol, RequiredBackend::SingBox)),
            badge
        );
        // A row written before iteration 74 could still say `xray`; the engine is already in the
        // name and must not be appended twice.
        assert_eq!(
            protocol_badge(&badge_row(protocol, RequiredBackend::Xray)),
            badge
        );
        // And `lx` is not an engine WARP runs on in this build, so a stray value cannot create
        // a `WGlx`/`MASQUElx` badge that no process would back.
        assert_eq!(
            protocol_badge(&badge_row(protocol, RequiredBackend::SingBoxLx)),
            badge
        );
    }
    // AmneziaWG is the counter-example: `AWG` names a protocol and lx is its real engine, so it
    // is suffixed. `AWG` is the one WARP-family label that is not a protocol+engine pair.
    assert_eq!(
        protocol_badge(&badge_row(ProtocolKind::Awg, RequiredBackend::SingBoxLx)),
        "AWGlx"
    );
    // The widest badge is what the protocol column must fit: `TROJANlx!` is nine cells, and a
    // marked MASQUE row is one cell narrower.
    let mut widest = badge_row(ProtocolKind::Trojan, RequiredBackend::SingBoxLx);
    widest.unencrypted = true;
    assert_eq!(protocol_badge(&widest), "TROJANlx!");
    let mut masque = badge_row(ProtocolKind::Masque, RequiredBackend::SingBox);
    masque.unencrypted = true;
    assert_eq!(protocol_badge(&masque), "MASQUEx!");
}

/// The last mark is the one that matters before sending traffic (`ADR-0214`): no encryption at
/// all. It is independent of the engine, so it sits after the engine suffix.
#[test]
fn an_unencrypted_node_says_so_with_a_bang_after_its_engine() {
    let mut summary = ServerSummary {
        id: ServerId::new(),
        group_id: GroupId::new(),
        protocol: ProtocolKind::Socks,
        required_backend: RequiredBackend::SingBox,
        address: Arc::from("127.0.0.1"),
        port: 1080,
        name: Arc::from("plain"),
        geo_country_code: None,
        geo_city: None,
        test_status: TestStatus::Unknown,
        latency_ms: None,
        speed_down_mbps: None,
        speed_up_mbps: None,
        traffic_up_total: 0,
        traffic_down_total: 0,
        sort_order: 0,
        search_key: Arc::from("plain"),
        update_rev: 1,
        measured_via_chain: false,
        unencrypted: true,
        test_degree: None,
        colo: None,
    };
    assert_eq!(protocol_badge(&summary), "SOCKS!");
    summary.protocol = ProtocolKind::Vless;
    summary.required_backend = RequiredBackend::SingBoxLx;
    assert_eq!(protocol_badge(&summary), "VLESSlx!");
}

#[test]
fn virtual_rows_clip_at_end() {
    let range = visible_projection_range(100_000, 99_975, 82);
    assert_eq!(range, 99_975..100_000);
}

// ── the `⇉` mark (`§7.4`'s last line, `CD-14`; `[C]` and leading `↠` were the earlier shapes) ──

/// A row whose last measurement ran through a chain says so, and one that did not is untouched.
///
/// Both halves matter: the mark is the only place a chained number is distinguishable from a
/// direct one, and a mark that appeared on every row would be a mark on none.
#[test]
fn a_chained_measurement_marks_the_result_cell() {
    let mut server = ServerSummary {
        id: ServerId::new(),
        group_id: GroupId::new(),
        protocol: ProtocolKind::Vless,
        required_backend: RequiredBackend::SingBox,
        address: Arc::from("example.com"),
        port: 443,
        name: Arc::from("node"),
        geo_country_code: None,
        geo_city: None,
        test_status: TestStatus::Available,
        latency_ms: Some(42),
        speed_down_mbps: None,
        speed_up_mbps: None,
        traffic_up_total: 0,
        traffic_down_total: 0,
        sort_order: 0,
        search_key: Arc::from("node"),
        update_rev: 1,
        measured_via_chain: false,
        unencrypted: false,
        test_degree: None,
        colo: None,
    };
    let (direct, _) = test_result_display(&server);
    assert_eq!(chain_marker(&server, direct.clone()), direct);
    assert!(!direct.contains("chain"));

    server.measured_via_chain = true;
    let (chained, _) = test_result_display(&server);
    assert_eq!(chain_marker(&server, chained), "42ms ⇉");
    // The suffix is what makes it fit a narrow column: `⇉` is one cell, `[C]` was four.
    assert_eq!(unicode_width::UnicodeWidthStr::width("⇉"), 1);
}

/// A row with no measurement has nothing to qualify. `" ⇉"` on an empty cell would claim a
/// measurement that never happened — and a `Running` row is the case that reaches this in
/// practice, because a test in flight is exactly when the cell is otherwise blank. (The mark was
/// `[C]`; a leading `↠` was tried and reverted; see `chain_marker`.)
#[test]
fn a_blank_result_is_never_marked() {
    let server = ServerSummary {
        id: ServerId::new(),
        group_id: GroupId::new(),
        protocol: ProtocolKind::Vless,
        required_backend: RequiredBackend::SingBox,
        address: Arc::from("example.com"),
        port: 443,
        name: Arc::from("node"),
        geo_country_code: None,
        geo_city: None,
        test_status: TestStatus::Unknown,
        latency_ms: None,
        speed_down_mbps: None,
        speed_up_mbps: None,
        traffic_up_total: 0,
        traffic_down_total: 0,
        sort_order: 0,
        search_key: Arc::from("node"),
        update_rev: 1,
        measured_via_chain: true,
        unencrypted: false,
        test_degree: None,
        colo: None,
    };
    let (blank, _) = test_result_display(&server);
    assert_eq!(blank, "");
    assert_eq!(chain_marker(&server, blank), "");

    // A running row is not blank — it says so — and the mark still applies to it.
    let mut running = server;
    running.test_status = TestStatus::Running;
    let (text, _) = test_result_display(&running);
    assert_eq!(chain_marker(&running, text), "testing… ⇉");
}
