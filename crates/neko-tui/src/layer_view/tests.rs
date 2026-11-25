// Tests extracted from `crates/neko-tui/src/layer_view.rs` (lines 394-628) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use neko_domain::{
    AppliedConnection, AppliedRuntime, ChainOutcome, GroupId, LayerMember, ProfileId, RestorePlan,
    RestoreRefusal, ServerId,
};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

fn summary() -> LayerSummary {
    LayerSummary {
        saved_at_ms: 1,
        profile_name_hint: "default".into(),
        primary_name_hint: Some("node".into()),
        aux_count: 2,
        zapret_count: 1,
        chain: true,
        socks: true,
        tun: false,
        system_proxy: false,
        saved_running: 3,
        saved_planned: 3,
    }
}

fn plan(skipped: Vec<Skipped>) -> RestorePlan {
    RestorePlan {
        profile_id: ProfileId::new(),
        socks: true,
        tun: false,
        tun_slot: None,
        tun_mega_slot: None,
        system_proxy: false,
        chain: ChainOutcome::On,
        primary: Some(LayerMember {
            group_id: GroupId::new(),
            group_name_hint: "g".into(),
            server_id: ServerId::new(),
            server_name_hint: "node".into(),
            slot: None,
            share_lan: false,
        }),
        aux: Vec::new(),
        mega: Vec::new(),
        zapret: Vec::new(),
        tier_armed: false,
        skipped,
        warnings: Vec::new(),
    }
}

fn preview(verdict: RestoreVerdict) -> LayerPreview {
    LayerPreview {
        summary: summary(),
        expected_generation: 3,
        verdict,
    }
}

fn runtime(primary: bool) -> RuntimeSnapshot {
    RuntimeSnapshot {
        desired: None,
        applied: AppliedRuntime {
            generation: 1,
            connections: if primary {
                vec![AppliedConnection {
                    server_id: ServerId::new(),
                    socks_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 2080),
                    primary: true,
                    share_lan: false,
                }]
            } else {
                Vec::new()
            },
            ..AppliedRuntime::default()
        },
        observed: neko_domain::ObservedRuntime::default(),
        chain: neko_domain::ChainSnapshot::default(),
    }
}

/// §13.5: an empty state reads as "nothing is up" rather than as a list of zeroes.
#[test]
fn an_empty_state_reads_as_nothing_is_up() {
    let mut empty = summary();
    empty.primary_name_hint = None;
    empty.aux_count = 0;
    empty.zapret_count = 0;
    empty.socks = false;
    assert_eq!(summary_line(&empty), "nothing is up");
    assert_eq!(current_line(&runtime(false)), "nothing is up");
}

/// §13.5: the replace prompt names **both** states, and the current one is read from the runtime.
#[test]
fn the_save_prompt_names_both_states() {
    let body = save_confirm_body(&summary(), &runtime(true));
    assert!(body.contains("already saved"), "{body}");
    assert!(body.contains("primary node"), "{body}");
    assert!(body.contains("2 AUX"), "{body}");
    assert!(body.contains("Enter / F2  replace"), "{body}");
    assert!(body.contains("Esc        cancel"), "{body}");
}

/// §13.5: the no-snapshot modal points at the key that fixes it, and never at a password.
#[test]
fn the_no_snapshot_modal_names_the_save_key() {
    let body = no_snapshot_body();
    assert!(body.contains("no snapshot"), "{body}");
    assert!(body.contains("Shift+F"), "{body}");
}

/// §13.5: a complete restore asks one question, and a partial one lists every skip with its
/// reason.
#[test]
fn the_restore_prompt_splits_complete_from_partial() {
    let complete = restore_confirm_body(&preview(RestoreVerdict::Ready(plan(Vec::new()))));
    assert!(
        complete.contains("Every current connection will be replaced"),
        "{complete}"
    );
    assert!(!complete.contains("will be skipped"), "{complete}");

    let partial = restore_confirm_body(&preview(RestoreVerdict::Ready(plan(vec![
        Skipped::Aux {
            name_hint: "gone".into(),
            group_hint: "g".into(),
            reason: SkipReason::ServerGone,
        },
        Skipped::Tun {
            reason: SkipReason::NotAuthorized,
        },
    ]))));
    assert!(partial.contains("will be skipped"), "{partial}");
    assert!(
        partial.contains("• gone: the server is no longer"),
        "{partial}"
    );
    assert!(
        partial.contains("• TUN: TUN needs the privileged helper: run `nekotui helper install`"),
        "the skip names the command that fixes it, not just the fact: {partial}"
    );
    assert!(partial.contains("Restore the rest?"), "{partial}");
}

/// §13.5: each refusal has its own sentence, and the chain one names the missing entry point.
#[test]
fn each_refusal_has_its_own_sentence() {
    for refusal in [
        RestoreRefusal::UnknownSchema { found: 4 },
        RestoreRefusal::CorruptLayer {
            reason: "bad".into(),
        },
        RestoreRefusal::PrimaryMissingForChain {
            name_hint: "entry".into(),
        },
    ] {
        let sentence = refusal_sentence(&refusal);
        assert!(!sentence.is_empty(), "{refusal:?}");
        assert!(refusal_body(&refusal).contains(&sentence));
    }
    assert!(
        refusal_sentence(&RestoreRefusal::PrimaryMissingForChain {
            name_hint: "entry".into()
        })
        .contains("entry")
    );
    // The no-primary case still reads as a sentence.
    assert!(
        refusal_sentence(&RestoreRefusal::PrimaryMissingForChain {
            name_hint: String::new()
        })
        .contains("the primary")
    );
}

/// The date arithmetic: the epoch reads as 1970-01-01, and a stamp this session knows the
/// answer for reads back the same. A leap-year rule improvised here is a bug with a date on it,
/// which is why the two boundaries are pinned rather than trusted.
#[test]
fn the_capture_time_reads_back_known_dates() {
    assert_eq!(utc_stamp(0), "1970-01-01 00:00 UTC");
    assert_eq!(utc_stamp(1_700_000_000_000), "2023-11-14 22:13 UTC");
    // A leap day, and the day after a leap year ends.
    assert_eq!(utc_stamp(1_709_164_800_000), "2024-02-29 00:00 UTC");
    assert_eq!(utc_stamp(1_740_787_200_000), "2025-03-01 00:00 UTC");
    // The relative half is monotone in the delta, and says nothing for a fresh capture.
    let saved = 10_000_000_000_000;
    assert_eq!(
        crate::layer_view::saved_when(saved, saved),
        "just now (2286-11-20 17:46 UTC)"
    );
    assert!(crate::layer_view::saved_when(saved, saved + 59_999).contains("just now"));
    assert!(crate::layer_view::saved_when(saved, saved + 60_000).contains("1 min ago"));
    assert!(crate::layer_view::saved_when(saved, saved + 3_600_000).contains("1 h ago"));
    assert!(crate::layer_view::saved_when(saved, saved + 86_400_000).contains("1 d ago"));
}

/// §13.5: every skip reason has a sentence, and none of them is empty.
#[test]
fn every_skip_reason_has_a_sentence() {
    for reason in [
        SkipReason::ServerGone,
        SkipReason::StrategyGone,
        SkipReason::ContainerMissing,
        SkipReason::Unsupported {
            protocol_hint: "MASQUE".into(),
        },
        SkipReason::ChainNotRestored,
        SkipReason::ChainTunDisabled,
        SkipReason::ChainNoAuxLeft,
        SkipReason::NeedsPrimary,
        SkipReason::PortBusy { port: 2081 },
        SkipReason::NotAuthorized,
        SkipReason::ExternallyModified,
        SkipReason::StartFailed,
        SkipReason::SystemProxyFailed,
        SkipReason::WarpSidecarFailed,
    ] {
        assert!(!reason_sentence(&reason).is_empty(), "{reason:?}");
    }
}

/// §13.6: a chain that could not be restored is said in words, not by colour.
#[test]
fn a_not_restored_chain_is_named_in_the_plan_line() {
    let mut not_restored = plan(Vec::new());
    not_restored.chain = ChainOutcome::NotRestored;
    assert!(plan_line(&not_restored).contains("chain not restored"));
    let mut off = plan(Vec::new());
    off.chain = ChainOutcome::Off;
    assert!(plan_line(&off).contains("chain off"));
}
