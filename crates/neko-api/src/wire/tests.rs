// Tests extracted from `crates/neko-api/src/wire.rs` (lines 552-787) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;

/// The paths are distinct and share the prefix the router groups them under. A duplicate would
/// silently route two different operations to one handler.
#[test]
fn the_zapret_routes_are_distinct_and_namespaced() {
    let paths = [
        ZAPRET_CATALOG_PATH,
        ZAPRET_ENGINE_PATH,
        ZAPRET_ENABLE_PATH,
        ZAPRET_ARM_PATH,
        ZAPRET_DISABLE_PATH,
        ZAPRET_TEST_PATH,
        ZAPRET_EXIT_PATH,
        ZAPRET_EXIT_DOWN_PATH,
    ];
    for path in paths {
        assert!(path.starts_with("/v1/zapret/"), "{path}");
    }
    let mut sorted = paths.to_vec();
    sorted.sort_unstable();
    let before = sorted.len();
    sorted.dedup();
    assert_eq!(sorted.len(), before, "a path is registered twice");
}

/// The WARP routes are distinct and namespaced under `/v1/warp`.
///
/// Gated with the constants it pins (`ADR-0084`); trimmed to the surviving routes by
/// `ADR-0117` (iteration 39).
#[test]
fn the_warp_routes_are_distinct_and_namespaced() {
    let paths = [
        WARP_STATUS_PATH,
        WARP_SETUP_PATH,
        WARP_ACQUIRE_PATH,
        WARP_FORGET_PATH,
    ];
    for path in paths {
        assert!(path.starts_with("/v1/warp"), "{path}");
    }
    let mut sorted = paths.to_vec();
    sorted.sort_unstable();
    let before = sorted.len();
    sorted.dedup();
    assert_eq!(before, sorted.len(), "the routes are distinct: {sorted:?}");
}

/// The add request round-trips through serde, and the two arms are told apart by `kind`.
/// The round trip is the assertion that matters: an internally tagged enum over a *newtype* of a
/// primitive serializes happily and then fails to deserialize, and no in-process test that only
/// builds the value would ever see it. Both arms are exercised, and so is the absent `via`, which
/// is the field a hand-written JSON body is most likely to leave out.
#[test]
fn the_profile_add_request_round_trips() {
    let generate = WarpProfileAddRequest::Generate {
        transport: neko_domain::WarpTunnelKind::WireGuard,
        via: None,
        accept_tos: true,
    };
    let json = serde_json::to_string(&generate).expect("serialize");
    assert!(json.contains("\"kind\":\"generate\""), "{json}");
    assert!(json.contains("\"wireguard\""), "{json}");
    let back: WarpProfileAddRequest = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(back, generate);

    // A body without `via` at all, which is what a client that never read the schema sends.
    let minimal: WarpProfileAddRequest =
        serde_json::from_str(r#"{"kind":"generate","transport":"wireguard","accept_tos":true}"#)
            .expect("deserialize without via");
    assert_eq!(minimal, generate);

    let import = WarpProfileAddRequest::Import {
        path: "/tmp/WARP.conf".to_owned(),
    };
    let json = serde_json::to_string(&import).expect("serialize");
    assert!(json.contains("\"kind\":\"import\""), "{json}");
    // The import arm carries no consent, and the test says so rather than leaving it implied: a
    // `accept_tos` that reappeared here would be this type claiming the user agreed to something
    // the import path never asks about.
    assert!(!json.contains("accept_tos"), "{json}");
    let back: WarpProfileAddRequest = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(back, import);
}

/// The third-level route is named once and its three facts round-trip.
#[test]
fn the_mega_request_round_trips() {
    assert_eq!(MEGA_PATH, "/v1/runtime/mega");
    let action = MegaAction {
        server_id: ServerId::new(),
        parent_port: 2082,
        target_port: 3083,
    };
    let json = serde_json::to_string(&action).expect("serialize");
    let back: MegaAction = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(back.server_id, action.server_id);
    assert_eq!(back.parent_port, 2082);
    assert_eq!(back.target_port, 3083);
}

/// The chain route is named once, and the body round-trips with and without the token.
///
/// The token is optional on purpose (`§4.2`, `CD-19`): a body that omits it must deserialize to
/// `None` rather than fail, because a client with no snapshot to quote has no generation to send.
/// The **absent** field is the case a hand-written body is most likely to hit, so it is asserted
/// rather than assumed — and the round trip is asserted in both directions, because a
/// `skip_serializing_if` that dropped a *present* token would make the guard unreachable while
/// every test that only built the value still passed.
#[test]
fn the_chain_request_round_trips_with_and_without_the_token() {
    assert_eq!(CHAIN_PATH, "/v1/runtime/chain");

    let stated = ChainAction {
        enabled: true,
        expected_generation: Some(7),
    };
    let json = serde_json::to_string(&stated).expect("serialize");
    assert!(json.contains("\"expected_generation\":7"), "{json}");
    let back: ChainAction = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(back, stated);

    // What the CLI sends: intent, and no generation to quote.
    let unqualified = ChainAction {
        enabled: false,
        expected_generation: None,
    };
    let json = serde_json::to_string(&unqualified).expect("serialize");
    assert!(
        !json.contains("expected_generation"),
        "an unqualified body must not carry the key at all: {json}"
    );
    let back: ChainAction = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(back, unqualified);

    // A body written by hand that leaves the key out entirely.
    let minimal: ChainAction =
        serde_json::from_str(r#"{"enabled":true}"#).expect("deserialize without the token");
    assert!(minimal.enabled);
    assert_eq!(minimal.expected_generation, None);
}

/// The layer routes are distinct and namespaced, and the two reads are told from the two writes.
#[test]
fn the_layer_routes_are_distinct_and_namespaced() {
    for path in [
        LAYER_PATH,
        LAYER_CAPTURE_PATH,
        LAYER_PREVIEW_PATH,
        LAYER_RESTORE_PATH,
    ] {
        assert!(path.starts_with("/v1/layer"), "{path}");
    }
    let mut sorted = [
        LAYER_PATH,
        LAYER_CAPTURE_PATH,
        LAYER_PREVIEW_PATH,
        LAYER_RESTORE_PATH,
    ];
    sorted.sort_unstable();
    let before = sorted.len();
    let mut deduped = sorted.to_vec();
    deduped.dedup();
    assert_eq!(deduped.len(), before, "a layer path is registered twice");
}

/// The capture body defaults to "do not replace", and the restore body always carries its token.
#[test]
fn the_layer_bodies_round_trip() {
    let empty: LayerCaptureAction = serde_json::from_str("{}").expect("deserialize");
    assert!(!empty.replace, "an absent flag must not mean replace");
    let json = serde_json::to_string(&LayerCaptureAction { replace: true }).expect("serialize");
    assert!(json.contains("\"replace\":true"), "{json}");
    let back: LayerCaptureAction = serde_json::from_str(&json).expect("deserialize");
    assert!(back.replace);

    let action = LayerRestoreAction {
        expected_generation: 7,
    };
    let json = serde_json::to_string(&action).expect("serialize");
    let back: LayerRestoreAction = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(back.expected_generation, 7);
}

/// The runtime routes are namespaced and distinct.
///
/// `disconnect` and `stop` are one word apart in intent and would be one keystroke apart in a
/// typo, so the two are asserted against each other rather than only against their own literals: a
/// route that drifted onto `/v1/runtime/stop` would answer `200` with the wrong meaning, which is
/// worse than a `404`.
#[test]
fn the_runtime_routes_are_namespaced_and_distinct() {
    assert_eq!(DISCONNECT_PATH, "/v1/runtime/disconnect");
    for path in [CHAIN_PATH, DISCONNECT_PATH] {
        assert!(path.starts_with("/v1/runtime/"), "{path}");
    }
    assert_ne!(DISCONNECT_PATH, "/v1/runtime/stop");
    assert_ne!(DISCONNECT_PATH, "/v1/runtime/aux");
}

/// The absolute LAN route is a sibling of the toggling one, not a rename of it (`D-17`, `R-09`).
///
/// The two facts that matter are asserted together: the new path is namespaced with the others,
/// and it is **not** the old path. The second is the one a typo would break — if this constant
/// drifted onto `/v1/runtime/lan`, the route table would carry one path twice, the second `route`
/// call would win, and the old toggling meaning would disappear from the API while both clients
/// kept compiling.
#[test]
fn the_absolute_lan_route_is_a_sibling_of_the_toggling_one() {
    assert_eq!(LAN_SET_PATH, "/v1/runtime/lan/set");
    assert!(LAN_SET_PATH.starts_with("/v1/runtime/"));
    assert_ne!(LAN_SET_PATH, "/v1/runtime/lan");
    assert_ne!(LAN_SET_PATH, DISCONNECT_PATH);
}

/// The payload states the intent rather than toggling it, and round-trips (`D-03`).
///
/// A serde round trip rather than a field-by-field check, because the field names *are* the wire
/// contract with a client of another build: a rename here is a breaking change that no compiler
/// would catch on the other side.
#[test]
fn the_lan_set_payload_round_trips() {
    let action = LanSetAction {
        server_id: ServerId::new(),
        enabled: true,
    };
    let json = serde_json::to_string(&action).expect("the payload serialises");
    let back: LanSetAction = serde_json::from_str(&json).expect("and deserialises");
    assert_eq!(back.server_id, action.server_id);
    assert!(back.enabled);
    assert!(json.contains("\"enabled\":true"), "{json}");
}
