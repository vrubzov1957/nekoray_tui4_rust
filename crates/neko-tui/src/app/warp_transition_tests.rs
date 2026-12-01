// Tests extracted from `crates/neko-tui/src/app.rs` (lines 9155-9381) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::{WarpMessage, WarpOutcome, apply_pending_warp};
use crate::state::{FlashSeverity, test_state};

/// The create is the **only** ending that asks the caller for a re-read, and it lands the cursor
/// on the node it made before it does.
///
/// Both halves matter and they are asserted together: a create that reported "nothing moved"
/// would leave the user's own keystroke invisible in the table, and one that placed no cursor
/// would leave the row it just made unselected — the group would have grown and nothing on screen
/// would say where.
#[test]
fn the_create_asks_for_a_re_read_and_lands_the_cursor_on_its_node() {
    let mut state = test_state();
    let row = neko_domain::ServerId::new();
    let reload = apply_pending_warp(
        &mut state,
        Ok(WarpOutcome {
            message: Some(WarpMessage::Added {
                name: "one".to_owned(),
                server_id: Some(row),
            }),
        }),
    );
    assert!(reload, "the catalogue grew, so the caller has to read it");
    assert_eq!(state.cursor_id, Some(row));
    let flash = state.flash.as_deref().expect("a create must say something");
    assert!(flash.contains("one"), "{flash}");
    assert_eq!(
        state.flash_severity,
        FlashSeverity::Success,
        "a create that worked is not an error"
    );
}

/// A create whose `ensure` failed still added the profile, so it still asks for the re-read: the
/// row is what §11.3 heals on the next connect, and a caller told "nothing moved" would show a
/// group that has not grown while the profile behind it exists.
#[test]
fn a_create_without_a_node_still_asks_for_the_re_read() {
    let mut state = test_state();
    let reload = apply_pending_warp(
        &mut state,
        Ok(WarpOutcome {
            message: Some(WarpMessage::Added {
                name: "one".to_owned(),
                server_id: None,
            }),
        }),
    );
    assert!(reload);
    assert_eq!(state.cursor_id, None, "there is no row to select");
}

/// A refusal from the create comes back **inside the modal**, with the settings the task carried
/// back, and it asks for no re-read: nothing was created, so the catalogue is what it was.
#[test]
fn a_refused_create_reopens_the_modal_with_its_settings() {
    use crate::state::ModalState;
    use neko_domain::WarpTunnelKind;

    let mut state = test_state();
    let error = neko_domain::PublicError::new(
        neko_domain::ErrorCode::WarpTosRequired,
        "the terms were not accepted",
    );
    let reload = apply_pending_warp(
        &mut state,
        Ok(WarpOutcome {
            message: Some(WarpMessage::DeviceRefused {
                error,
                transport: WarpTunnelKind::Masque,
                via: Some(2085),
            }),
        }),
    );
    assert!(!reload);
    let Some(ModalState::WarpAdd {
        source: crate::state::AcquisitionSource::Warp,
        proton: _,
        transport,
        via,
        error,
        ..
    }) = state.modal.as_ref()
    else {
        panic!("the refusal has to reopen the modal it came from");
    };
    assert_eq!(
        *transport,
        WarpTunnelKind::Masque,
        "the chosen transport survives, which is the property the synchronous version got by not closing"
    );
    assert_eq!(*via, Some(2085), "and so does the chosen via port");
    assert!(
        error
            .as_deref()
            .is_some_and(|text| text.contains("Cloudflare")),
        "the refusal is shown inside the modal: {error:?}"
    );
}
/// A panel with one device and the given rows, ready for a key.
fn panel(endpoints: Vec<neko_domain::WarpEndpointSummary>) -> crate::state::ModalState {
    crate::state::ModalState::WarpAdd {
        source: crate::state::AcquisitionSource::Warp,
        proton: Box::new(crate::state::ProtonPanel::new()),
        transport: neko_domain::WarpTunnelKind::WireGuard,
        via: None,
        field: 3,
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
        endpoints,
        endpoints_for: Some("row-1".to_owned()),
        endpoint_index: 0,
        bottom_row: 1,
        picking: false,
        busy: crate::state::WarpBusy::Idle,
        seed: 1,
        round: 0,
    }
}

fn endpoint(address: &str, colo: Option<&str>, latency: u32) -> neko_domain::WarpEndpointSummary {
    neko_domain::WarpEndpointSummary {
        address: address.to_owned(),
        port: 2408,
        colo: colo.map(str::to_owned),
        latency_ms: Some(latency),
        measured_at_ms: 0,
    }
}

/// A duplicate is a notice **over** the panel, and closing it puts the panel back ready for a
/// key — not stuck in the `Accepting` state the refusal ended.
#[test]
fn a_duplicate_wraps_the_panel_and_leaves_it_ready() {
    use crate::state::{ModalState, WarpBusy};

    let mut state = test_state();
    state.modal = Some(panel(Vec::new()));
    if let Some(ModalState::WarpAdd { busy, .. }) = state.modal.as_mut() {
        *busy = WarpBusy::Accepting;
    }
    let reload = apply_pending_warp(
        &mut state,
        Ok(WarpOutcome {
            message: Some(WarpMessage::Duplicate {
                message: "this device and endpoint already have a node".to_owned(),
            }),
        }),
    );
    assert!(!reload);
    let Some(ModalState::WarpNotice {
        title,
        message,
        previous,
    }) = &state.modal
    else {
        panic!("a duplicate is its own modal, as the maintainer asked");
    };
    assert!(title.contains("Duplicate"), "{title}");
    assert!(message.contains("already"), "{message}");
    let ModalState::WarpAdd { busy, .. } = previous.as_ref() else {
        panic!("the panel is the state underneath");
    };
    assert_eq!(*busy, WarpBusy::Idle);
}

/// A finished scan lands sorted, selects the best **desirable** row, and counts the round — so
/// `n` resumes rather than repeating the batch.
#[test]
fn a_finished_scan_selects_the_best_desirable_endpoint() {
    use crate::state::{ModalState, WarpBusy};

    let mut state = test_state();
    state.status.warp_unwanted_colos = vec!["DME".to_owned()];
    state.modal = Some(panel(Vec::new()));
    let rows = vec![
        endpoint("8.6.112.1", Some("DME"), 5),
        endpoint("188.114.96.96", Some("ARN"), 90),
        endpoint("162.159.195.1", Some("WAW"), 20),
    ];
    apply_pending_warp(
        &mut state,
        Ok(WarpOutcome {
            message: Some(WarpMessage::Endpoints { endpoints: rows }),
        }),
    );
    let Some(ModalState::WarpAdd {
        source: crate::state::AcquisitionSource::Warp,
        proton: _,
        endpoints,
        endpoint_index,
        bottom_row,
        round,
        busy,
        ..
    }) = &state.modal
    else {
        panic!("the panel stays open after a scan");
    };
    assert_eq!(
        endpoints
            .iter()
            .map(|row| row.address.as_str())
            .collect::<Vec<_>>(),
        ["162.159.195.1", "188.114.96.96", "8.6.112.1"],
        "a DME row at 5 ms is still below a desirable one at 90 ms"
    );
    assert_eq!(*endpoint_index, 0, "the top row is selected by default");
    assert_eq!(
        *bottom_row, 0,
        "the cursor stays on Scan: the list is entered through Select node"
    );
    assert_eq!(*round, 1);
    assert_eq!(*busy, WarpBusy::Idle);
}

/// The account/catalogue answer fills the Proton half without closing it, keeps the `via` the
/// request used, and leaves the cursor on the account row so Create is the next decision.
#[test]
fn a_proton_acquire_fills_the_open_panel_and_names_creation() {
    use crate::state::{AcquisitionSource, ModalState, ProtonPanel, WarpBusy};

    let mut state = test_state();
    state.modal = Some(ModalState::WarpAdd {
        source: AcquisitionSource::Proton,
        proton: Box::new(ProtonPanel::new()),
        transport: neko_domain::WarpTunnelKind::WireGuard,
        via: None,
        field: 1,
        error: Some("stale error".to_owned()),
        section: 0,
        devices: Vec::new(),
        device_index: 0,
        devices_loaded: true,
        endpoints: Vec::new(),
        endpoints_for: None,
        endpoint_index: 0,
        bottom_row: 0,
        picking: false,
        busy: WarpBusy::ProtonAcquiring,
        seed: 1,
        round: 0,
    });
    let account = neko_domain::ProtonAccountSummary {
        plan: "free".to_owned(),
        max_connect: 2,
        data_limit: None,
        cert_mode: "session".to_owned(),
        cert_expires_at: Some(1_830_297_600),
        refresh_at: None,
        device_name: "nekotui".to_owned(),
    };
    let catalog = neko_domain::ProtonCatalog {
        fetched_at_ms: 1,
        servers: Vec::new(),
    };
    let reload = apply_pending_warp(
        &mut state,
        Ok(WarpOutcome {
            message: Some(WarpMessage::ProtonAcquired {
                acquired: neko_control::ProtonAcquired {
                    account,
                    catalog,
                    created: true,
                    cached: false,
                },
                via: Some(2085),
            }),
        }),
    );

    assert!(
        !reload,
        "the modal will make the node; the table has not moved"
    );
    let Some(ModalState::WarpAdd {
        proton,
        error,
        busy,
        via,
        ..
    }) = state.modal.as_ref()
    else {
        panic!("the panel stays open for Create");
    };
    assert!(proton.loaded, "the snapshot is now the panel's");
    assert_eq!(
        proton.account.as_ref().map(|a| a.plan.as_str()),
        Some("free")
    );
    assert!(proton.catalog.is_some());
    assert_eq!(*via, Some(2085), "the via the request used is kept");
    assert!(error.is_none(), "the previous error is cleared");
    assert_eq!(*busy, WarpBusy::Idle);
    assert!(
        state
            .flash
            .as_deref()
            .is_some_and(|text| text.contains("account created")),
        "the flash says the account is new: {:?}",
        state.flash
    );
}

/// A written Proton node closes the panel, moves the cursor to the row it made, and asks for the
/// re-read — the same ending as a WARP create, because the row is an ordinary group row.
#[test]
fn a_proton_node_lands_the_cursor_and_asks_for_the_re_read() {
    let mut state = test_state();
    let row = neko_domain::ServerId::new();
    let reload = apply_pending_warp(
        &mut state,
        Ok(WarpOutcome {
            message: Some(WarpMessage::ProtonAdded {
                name: "Proton NL NL-FREE#285 (est. 2028-01-01)".to_owned(),
                server_id: Some(row),
            }),
        }),
    );

    assert!(reload, "the group grew, so the caller reads it");
    assert!(state.modal.is_none(), "the panel has done its job");
    assert_eq!(state.cursor_id, Some(row));
    assert!(
        state
            .flash
            .as_deref()
            .is_some_and(|text| text.contains("Proton node added")),
        "{:?}",
        state.flash
    );
}
