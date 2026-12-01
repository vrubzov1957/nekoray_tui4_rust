// Tests extracted from `crates/neko-tui/src/app.rs` (lines 11452-11674) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::{PendingWork, handle_modal_key};
use crate::state::{ModalState, test_state};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

fn endpoint(address: &str, colo: &str, latency: u32) -> neko_domain::WarpEndpointSummary {
    neko_domain::WarpEndpointSummary {
        address: address.to_owned(),
        port: 2408,
        colo: Some(colo.to_owned()),
        latency_ms: Some(latency),
        measured_at_ms: 0,
    }
}

/// A stored device with two measured rows, the cursor on `Scan` and the star on the first row.
fn panel() -> ModalState {
    ModalState::WarpAdd {
        source: crate::state::AcquisitionSource::Warp,
        proton: Box::new(crate::state::ProtonPanel::new()),
        transport: neko_domain::WarpTunnelKind::WireGuard,
        via: None,
        field: 0,
        error: None,
        section: 1,
        devices: vec![neko_domain::WarpDeviceSummary {
            id: "row-1".to_owned(),
            name: "2de4 (WireGuard)".to_owned(),
            kind: neko_domain::WarpTunnelKind::WireGuard,
            device_id: "dev-2de4".to_owned(),
            created_at_ms: 0,
            last_used_at_ms: None,
        }],
        device_index: 0,
        devices_loaded: true,
        endpoints: vec![
            endpoint("188.114.96.96", "ARN", 41),
            endpoint("8.6.112.1", "WAW", 20),
        ],
        endpoints_for: Some("row-1".to_owned()),
        endpoint_index: 0,
        bottom_row: 0,
        picking: false,
        busy: crate::state::WarpBusy::Idle,
        seed: 1,
        round: 0,
    }
}

fn press(
    client: &neko_api::Client,
    rt: &tokio::runtime::Handle,
    state: &mut crate::state::UiState,
    pending: &mut PendingWork,
    code: KeyCode,
) {
    handle_modal_key(
        client,
        rt,
        state,
        pending,
        KeyEvent::new(code, KeyModifiers::NONE),
    )
    .expect("the panel takes the key");
}

fn fields(state: &crate::state::UiState) -> (u8, usize, usize, bool) {
    let Some(ModalState::WarpAdd {
        source: crate::state::AcquisitionSource::Warp,
        proton: _,
        section,
        bottom_row,
        endpoint_index,
        picking,
        ..
    }) = state.modal.as_ref()
    else {
        panic!("the panel stays open");
    };
    (*section, *bottom_row, *endpoint_index, *picking)
}

/// The client is pointed at a closed port: these keys read and write the panel only, and a test
/// that reached the network would be testing something else.
fn client() -> neko_api::Client {
    neko_api::Client::Remote(
        neko_api::RemoteClient::new("http://127.0.0.1:1".to_owned(), "t".to_owned())
            .expect("a client is buildable"),
    )
}

/// Without the selection mode the measured rows are not on the ring: `↓` walks
/// `Scan → Select node → Create` and then leaves the half, so no arrow can star a row.
#[tokio::test]
async fn arrows_walk_the_three_buttons_and_never_the_list() {
    let rt = tokio::runtime::Handle::current();
    let client = client();
    let mut state = test_state();
    state.modal = Some(panel());
    let mut pending = PendingWork::default();

    press(&client, &rt, &mut state, &mut pending, KeyCode::Down);
    assert_eq!(fields(&state), (1, 1, 0, false), "Scan → Select node");
    press(&client, &rt, &mut state, &mut pending, KeyCode::Down);
    assert_eq!(fields(&state), (1, 2, 0, false), "Select node → Create");
    assert_eq!(
        fields(&state).2,
        0,
        "passing the list did not star its second row"
    );
    press(&client, &rt, &mut state, &mut pending, KeyCode::Down);
    assert_eq!(fields(&state).0, 0, "Create → the device half");
    press(&client, &rt, &mut state, &mut pending, KeyCode::Up);
    assert_eq!(fields(&state).1, 2, "Up from the first device row → Create");
    press(&client, &rt, &mut state, &mut pending, KeyCode::Up);
    press(&client, &rt, &mut state, &mut pending, KeyCode::Up);
    assert_eq!(fields(&state), (1, 0, 0, false), "Select node → Scan");
    press(&client, &rt, &mut state, &mut pending, KeyCode::Up);
    assert_eq!(fields(&state).0, 0, "Scan → the device action row");
}

/// Inside the list only `Enter` stars a row; walking, `y` and `Esc` leave the star alone, and
/// `Esc` leaves the mode instead of closing the panel.
#[tokio::test]
async fn the_star_moves_only_when_enter_lands_on_a_row() {
    let rt = tokio::runtime::Handle::current();
    let client = client();
    let mut state = test_state();
    state.modal = Some(panel());
    let mut pending = PendingWork::default();

    press(&client, &rt, &mut state, &mut pending, KeyCode::Down);
    press(&client, &rt, &mut state, &mut pending, KeyCode::Enter);
    assert_eq!(
        fields(&state),
        (1, 0, 0, true),
        "Select node opens the list on the starred row"
    );

    press(&client, &rt, &mut state, &mut pending, KeyCode::Down);
    assert_eq!(fields(&state), (1, 1, 0, true), "the cursor moved");
    assert_eq!(fields(&state).2, 0, "but the star did not");
    press(&client, &rt, &mut state, &mut pending, KeyCode::Char('y'));
    assert_eq!(
        fields(&state),
        (1, 1, 0, true),
        "the mode refuses every key but navigation and Enter"
    );

    press(&client, &rt, &mut state, &mut pending, KeyCode::Enter);
    assert_eq!(
        fields(&state),
        (1, 1, 1, false),
        "Enter stars the row it is on and leaves the list"
    );

    // Re-enter, walk to the other row and leave with `Esc`: no star change, panel still open.
    press(&client, &rt, &mut state, &mut pending, KeyCode::Enter);
    press(&client, &rt, &mut state, &mut pending, KeyCode::Up);
    assert_eq!(fields(&state), (1, 0, 1, true));
    press(&client, &rt, &mut state, &mut pending, KeyCode::Esc);
    assert_eq!(
        fields(&state),
        (1, 1, 1, false),
        "Esc leaves the list, keeps the star and keeps the panel"
    );
}

/// `s` is the button's own hotkey: it opens the list from either half, like `n` and `y` work
/// without walking the ring first.
#[tokio::test]
async fn the_select_hotkey_opens_the_list_from_the_device_half() {
    let rt = tokio::runtime::Handle::current();
    let client = client();
    let mut state = test_state();
    state.modal = Some(panel());
    if let Some(ModalState::WarpAdd {
        source: crate::state::AcquisitionSource::Warp,
        proton: _,
        section,
        endpoint_index,
        ..
    }) = state.modal.as_mut()
    {
        *section = 0;
        *endpoint_index = 1;
    }
    let mut pending = PendingWork::default();

    press(&client, &rt, &mut state, &mut pending, KeyCode::Char('s'));
    assert_eq!(
        fields(&state),
        (1, 1, 1, true),
        "the list opens on the starred row, from the top half"
    );
}

/// The device selector answers to `[`/`]` as well as `←`/`→`, because that is the gesture the
/// group bar uses.
#[tokio::test]
async fn the_device_selector_also_walks_with_brackets() {
    let rt = tokio::runtime::Handle::current();
    let client = client();
    let mut state = test_state();
    state.modal = Some(panel());
    let mut pending = PendingWork::default();

    let index = |state: &crate::state::UiState| {
        let Some(ModalState::WarpAdd { device_index, .. }) = state.modal.as_ref() else {
            panic!("the panel stays open");
        };
        *device_index
    };
    if let Some(ModalState::WarpAdd { section, field, .. }) = state.modal.as_mut() {
        *section = 0;
        // Row 0 is the Source selector; the device walk lives on row 1.
        *field = 1;
    }

    press(&client, &rt, &mut state, &mut pending, KeyCode::Char(']'));
    assert_eq!(index(&state), 1, "] walks forward to `New`");
    press(&client, &rt, &mut state, &mut pending, KeyCode::Char(']'));
    assert_eq!(index(&state), 0, "and wraps");
    press(&client, &rt, &mut state, &mut pending, KeyCode::Char('['));
    assert_eq!(index(&state), 1, "[ walks back");
    press(&client, &rt, &mut state, &mut pending, KeyCode::Right);
    assert_eq!(index(&state), 0, "the arrows still do the same");
}

/// Flipping the source in either direction leaves the cursor on the selector itself. A cursor that
/// jumped to `Account`/`Device` made the row the user was changing lose its highlight, and the next
/// Left/Right silently edited a different value.
#[tokio::test]
async fn the_source_selector_keeps_the_cursor_when_it_flips_either_way() {
    let rt = tokio::runtime::Handle::current();
    let client = client();
    let mut state = test_state();
    state.modal = Some(panel());
    let mut pending = PendingWork::default();
    if let Some(ModalState::WarpAdd { source, field, .. }) = state.modal.as_mut() {
        *source = crate::state::AcquisitionSource::Proton;
        *field = 0;
    }

    press(&client, &rt, &mut state, &mut pending, KeyCode::Left);
    let Some(ModalState::WarpAdd { source, field, .. }) = state.modal.as_ref() else {
        panic!("the panel stays open");
    };
    assert_eq!(*source, crate::state::AcquisitionSource::Warp);
    assert_eq!(*field, 0, "Proton → WARP keeps the Source row focused");

    press(&client, &rt, &mut state, &mut pending, KeyCode::Right);
    let Some(ModalState::WarpAdd { source, field, .. }) = state.modal.as_ref() else {
        panic!("the panel stays open");
    };
    assert_eq!(*source, crate::state::AcquisitionSource::Proton);
    assert_eq!(*field, 0, "WARP → Proton keeps the Source row focused");
}

/// The first row is the source selector: switching it to Proton turns the same modal into the
/// horizontal catalogue form, and the country/server/port selectors walk the snapshot rather than
/// asking the network.
#[tokio::test]
async fn the_source_row_switches_to_proton_and_the_selectors_walk_the_catalogue() {
    let rt = tokio::runtime::Handle::current();
    let client = client();
    let mut state = test_state();
    state.modal = Some(panel());
    let mut pending = PendingWork::default();
    if let Some(ModalState::WarpAdd { section, field, .. }) = state.modal.as_mut() {
        *section = 0;
        *field = 0;
    }

    press(&client, &rt, &mut state, &mut pending, KeyCode::Right);
    let Some(ModalState::WarpAdd { source, field, .. }) = state.modal.as_ref() else {
        panic!("the panel stays open");
    };
    assert_eq!(*source, crate::state::AcquisitionSource::Proton);
    assert_eq!(*field, 0, "the cursor stays on the Source row");

    // A synthetic snapshot: two countries, one server each, so the selectors have something to walk.
    let server = |id: &str, country: &str| neko_domain::ProtonServerSummary {
        id: id.to_owned(),
        name: format!("{country}-FREE#1"),
        country: country.to_owned(),
        city: None,
        tier: 0,
        load: 10,
        score: 1.0,
        entry_ip: "198.51.100.1".to_owned(),
        exit_ip: "198.51.100.2".to_owned(),
        public_key: "AAAA".to_owned(),
        status: 1,
    };
    if let Some(ModalState::WarpAdd { proton, .. }) = state.modal.as_mut() {
        proton.loaded = true;
        proton.catalog = Some(neko_domain::ProtonCatalog {
            fetched_at_ms: 1,
            servers: vec![server("a", "NL"), server("b", "US")],
        });
        proton.clamp();
    }

    press(&client, &rt, &mut state, &mut pending, KeyCode::Down);
    press(&client, &rt, &mut state, &mut pending, KeyCode::Down);
    press(&client, &rt, &mut state, &mut pending, KeyCode::Down);
    assert!(
        matches!(
            state.modal.as_ref(),
            Some(ModalState::WarpAdd { field: 3, .. })
        ),
        "Source → Account → Via → Country"
    );
    press(&client, &rt, &mut state, &mut pending, KeyCode::Right);
    let Some(ModalState::WarpAdd { proton, .. }) = state.modal.as_ref() else {
        panic!("the panel stays open");
    };
    assert_eq!(proton.country().as_deref(), Some("US"));
    assert_eq!(proton.server_index, 0, "a country change resets the server");

    // Country → Server: the server selector reads the catalogue for the **new** country, so it
    // holds the single US row, not the NL one that was highlighted before.
    press(&client, &rt, &mut state, &mut pending, KeyCode::Down);
    assert!(
        matches!(
            state.modal.as_ref(),
            Some(ModalState::WarpAdd { field: 4, .. })
        ),
        "Country → Server"
    );
    press(&client, &rt, &mut state, &mut pending, KeyCode::Right);
    let Some(ModalState::WarpAdd { proton, .. }) = state.modal.as_ref() else {
        panic!("the panel stays open");
    };
    assert_eq!(proton.server().map(|server| server.id.as_str()), Some("b"));

    // Server → Port, and the port selector really cycles: the panel starts on the official
    // `51820`, which is the **last** entry of the ascending list, so one step forward wraps to the
    // first entry rather than leaving the value untouched.
    press(&client, &rt, &mut state, &mut pending, KeyCode::Down);
    assert!(
        matches!(
            state.modal.as_ref(),
            Some(ModalState::WarpAdd { field: 5, .. })
        ),
        "Server → Port"
    );
    let Some(ModalState::WarpAdd { proton, .. }) = state.modal.as_ref() else {
        panic!("the panel stays open");
    };
    assert_eq!(
        proton.port(),
        neko_domain::PROTON_DEFAULT_PORT,
        "the selector starts on the official port"
    );
    press(&client, &rt, &mut state, &mut pending, KeyCode::Right);
    let Some(ModalState::WarpAdd { proton, .. }) = state.modal.as_ref() else {
        panic!("the panel stays open");
    };
    assert_eq!(proton.port(), neko_domain::PROTON_PORTS[0]);
    assert_ne!(proton.port(), neko_domain::PROTON_DEFAULT_PORT);
}

/// `Enter` on Create with no account is answered inside the panel: nothing is written and the
/// user is told the one key that makes the node possible, rather than a request that would fail
/// somewhere else with a provider error.
#[tokio::test]
async fn enter_on_create_without_an_account_explains_the_account_row() {
    let rt = tokio::runtime::Handle::current();
    let client = client();
    let mut state = test_state();
    state.modal = Some(panel());
    let mut pending = PendingWork::default();
    if let Some(ModalState::WarpAdd {
        source,
        field,
        busy,
        ..
    }) = state.modal.as_mut()
    {
        *source = crate::state::AcquisitionSource::Proton;
        *field = 6;
        *busy = crate::state::WarpBusy::Idle;
    }

    press(&client, &rt, &mut state, &mut pending, KeyCode::Enter);

    let Some(ModalState::WarpAdd {
        source,
        field,
        error,
        ..
    }) = state.modal.as_ref()
    else {
        panic!("a refusal keeps the panel open");
    };
    assert_eq!(*source, crate::state::AcquisitionSource::Proton);
    assert_eq!(*field, 6, "the cursor stays on the row that refused");
    assert!(
        error
            .as_deref()
            .is_some_and(|text| text.contains("press Enter on the Account row")),
        "the error names the account row: {error:?}"
    );
}
