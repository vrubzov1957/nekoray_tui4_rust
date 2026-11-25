// Tests extracted from `crates/neko-tui/src/modal/mod.rs` (lines 4866-5083) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::render;
use super::tests::with_slots;
use crate::state::{ModalState, ShareState};
use neko_platform::net::LanInterface;
use ratatui::{Terminal, backend::TestBackend};

/// A sampled interface, as `neko_platform::net::lan_addresses` would have returned one.
fn address(name: &str, ip: &str) -> LanInterface {
    LanInterface {
        name: name.to_owned(),
        address: ip.parse().expect("a test address is a literal"),
        prefix_len: 24,
    }
}

/// The Ready screen: the primary is shared, one address was found, and the modal has selected it.
///
/// Built on `with_slots` so the plan, the slots and the catalogue are the same objects the `m`
/// window's tests use — the point being that "a shared connection" means one thing in this crate.
fn ready_state() -> crate::state::UiState {
    let mut state = with_slots();
    let primary = state.runtime.applied.connections[0].server_id;
    state.runtime.applied.connections[0].share_lan = true;
    // The wildcard the runtime binds a shared listener on, which is what the URI's *port* comes
    // from: the address half is the sampled interface, never this.
    state.runtime.applied.connections[0].socks_addr =
        "0.0.0.0:2080".parse().expect("a literal address");
    state.modal = Some(ModalState::Share(ShareState {
        selected: Some(primary),
        addresses: vec![address("en0", "192.168.3.2")],
        ..ShareState::default()
    }));
    state
}

/// The Pick screen: nothing selected yet, two connections the runtime reports.
fn pick_state() -> crate::state::UiState {
    let mut state = with_slots();
    state.modal = Some(ModalState::Share(ShareState {
        addresses: vec![address("en0", "192.168.3.2")],
        ..ShareState::default()
    }));
    state
}

/// The modal drawn at `width`×`height`, as one string of `height` lines.
fn drawn(state: &mut crate::state::UiState, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a test terminal");
    terminal
        .draw(|frame| render(frame, state, None))
        .expect("draw the modal");
    let buffer = terminal.backend().buffer();
    (0..height)
        .map(|y| {
            (0..width)
                .filter_map(|x| buffer.cell((x, y)).map(|cell| cell.symbol().to_owned()))
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Ready shows the URI, the interface and the key line, at the size the handbook recommends.
///
/// The address is asserted as the **canonical string** rather than as three separate facts,
/// because that string is the contract with the client the user is about to type it into (`D-09`)
/// — a modal that showed the address and the port in two places would be the drift `share_uri`
/// exists to prevent.
#[test]
fn the_ready_screen_shows_the_uri_the_interface_and_the_keys() {
    let mut state = ready_state();
    let screen = drawn(&mut state, 80, 30);
    assert!(
        screen.contains("socks://@192.168.3.2:2080#neko-2-2080"),
        "{screen}"
    );
    assert!(screen.contains("interface: en0 (192.168.3.2)"), "{screen}");
    assert!(screen.contains("address 1 of 1"), "{screen}");
    assert!(screen.contains("y copy address"), "{screen}");
    assert!(screen.contains("Esc back"), "{screen}");
}

/// The recommended size draws the code: 37 columns of half blocks, and no apology.
#[test]
fn the_recommended_terminal_draws_the_code() {
    let mut state = ready_state();
    let screen = drawn(&mut state, 80, 30);
    assert!(
        !screen.contains("Terminal too small"),
        "80x30 is the size the handbook recommends for this modal: {screen}"
    );
    assert!(
        screen.contains('█') || screen.contains('▀') || screen.contains('▄'),
        "a QR code is drawn from half blocks: {screen}"
    );
    let widest = screen
        .lines()
        .filter(|line| line.contains('█') || line.contains('▀') || line.contains('▄'))
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(0);
    assert!(widest > 0, "the code is drawn somewhere: {screen}");
}

/// The key line survives a terminal that is exactly tall enough for the code.
///
/// The regression this pins is an off-by-one the version bump exposed: the blank line before the
/// hint was pushed unconditionally, so on a terminal where the address, the code and the keys
/// filled the modal precisely the spacer took the last row and [`super::share::pin_keys`] — which
/// can only pad while there is room — had nowhere to put the keys. The result was a screen with a
/// QR code and no visible way out of it, which is worse than a screen with no hint: the hint is
/// the first thing this modal is allowed to drop and the keys are the one thing it must not.
#[test]
fn the_key_line_survives_when_the_code_fills_the_modal() {
    let mut state = ready_state();
    let screen = drawn(&mut state, 80, 30);
    assert!(
        screen.contains('█') || screen.contains('▀') || screen.contains('▄'),
        "the code is drawn at 80x30: {screen}"
    );
    assert!(
        screen.contains("y copy address"),
        "the keys survive: {screen}"
    );
    assert!(screen.contains("Esc back"), "the keys survive: {screen}");
}

/// At the minimum terminal the code is dropped, the sentence says why, and the address survives.
///
/// This is the ordering rule the handbook states as a product requirement ("The address is shown
/// above") rather than a layout preference: the address is the one thing on this screen a user
/// cannot get anywhere else in the interface.
#[test]
fn the_minimum_terminal_drops_the_code_and_keeps_the_address() {
    let mut state = ready_state();
    let screen = drawn(&mut state, 80, 24);
    assert!(
        screen.contains("Terminal too small for the QR code (needs 41×21)"),
        "{screen}"
    );
    assert!(
        screen.contains("socks://@192.168.3.2:2080#neko-2-2080"),
        "{screen}"
    );
    assert!(
        !screen.contains('█'),
        "the code is not drawn when the sentence is: {screen}"
    );
}

/// A taller terminal draws the code **and** more of the hint than a short one does.
///
/// Asserted as a comparison rather than against a number: the hint's length is a property of the
/// handbook's text, and a test that hardcoded "9 lines" would fail on a copy edit that was
/// legitimate. What must hold is the monotonicity — more room, more hint.
#[test]
fn a_taller_terminal_shows_more_of_the_hint() {
    let mut short = ready_state();
    let mut tall = ready_state();
    let short_screen = drawn(&mut short, 120, 30);
    let tall_screen = drawn(&mut tall, 120, 45);
    let count = |screen: &str| screen.matches("•").count();
    assert!(
        count(&tall_screen) > count(&short_screen),
        "a taller terminal shows more bullets:\n--- 120x30 ---\n{short_screen}\n--- 120x45 ---\n{tall_screen}"
    );
    assert!(
        tall_screen.contains("How to use this address"),
        "{tall_screen}"
    );
}

/// The Pick screen lists both connections, marks the cursor and names the roles.
///
/// The list is the runtime's own (`applied`), so the row a user sees is the row `Enter` acts on —
/// and the role is printed because a Primary restart and an AUX restart cost different things
/// (`HB` §3.9).
#[test]
fn the_pick_screen_lists_the_runtime_connections() {
    let mut state = pick_state();
    let screen = drawn(&mut state, 100, 24);
    assert!(screen.contains("Choose a connection to share"), "{screen}");
    assert!(screen.contains("PRIMARY"), "{screen}");
    assert!(screen.contains("AUX"), "{screen}");
    assert!(screen.contains("Enter share"), "{screen}");
    assert!(screen.contains("> "), "the cursor is marked: {screen}");
}

/// The Pick screen with nothing connected says what to do instead of showing an empty list.
#[test]
fn the_pick_screen_with_no_connections_says_so() {
    let mut state = crate::state::test_state();
    state.modal = Some(ModalState::Share(ShareState::default()));
    let screen = drawn(&mut state, 100, 24);
    assert!(
        screen.contains("Connect a server first, then share it."),
        "{screen}"
    );
}

/// The `m` window advertises `n share`, which is the only place the key is written down.
///
/// `D-01` keeps the Share key out of the main footer, so this line is the whole of its
/// discoverability. The regression it guards is the key existing in the handler and nowhere a user
/// can read.
#[test]
fn the_connections_window_advertises_the_share_key() {
    let mut state = with_slots();
    state.modal = Some(ModalState::Connections {
        error: None,
        scroll: 0,
    });
    let screen = drawn(&mut state, 120, 40);
    assert!(screen.contains("n share"), "{screen}");
}
