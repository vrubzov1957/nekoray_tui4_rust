//! Persistence helpers for the zapret strategy catalog.
//!
//! This module owns the row shapes, the column list used by the compact summary query, and the
//! string encodings shared by the SQL in [`crate::actor`]. It deliberately knows nothing about
//! TOML, argv or engines: the IR goes in and comes out unchanged.

use crate::actor::{invalid_db, parse_id};
use neko_domain::{
    CapabilityTier, PlatformMask, RawEngineKind, TestOutcome, ZapretEngineSnapshot,
    ZapretEngineStatus, ZapretStrategyId, ZapretStrategySummary, ZapretTestDegree,
};
use rusqlite::Row;

/// Columns read by [`crate::actor`]'s summary query.
///
/// `ir_json` and `provenance_json` are absent on purpose: the list path must never materialise the
/// full strategy, exactly as `SUMMARY_COLUMNS` for servers never selects `spec_json`.
pub(crate) const ZAPRET_SUMMARY_COLUMNS: &str = "id,group_id,name,tier,platform_mask,active,test_outcome,last_test_at,update_rev,test_answered,test_total,test_clear_groups,engine_family,test_partial_groups";

/// Lowercased strategy name, the only user-searchable field of a summary row.
pub(crate) fn search_key(name: &str) -> String {
    name.trim().to_lowercase()
}

pub(crate) fn row_zapret_summary(row: &Row<'_>) -> rusqlite::Result<ZapretStrategySummary> {
    let id: ZapretStrategyId = parse_id(row.get::<_, String>(0)?)?;
    let group_id = parse_id(row.get::<_, String>(1)?)?;
    let tier_text: String = row.get(3)?;
    let tier = tier_from_db(&tier_text).ok_or_else(|| invalid_db("invalid zapret tier"))?;
    let platform_bits = u8::try_from(row.get::<_, i64>(4)?).unwrap_or(u8::MAX);
    let active = row.get::<_, i64>(5)? != 0;
    let outcome_text: String = row.get(6)?;
    let outcome =
        test_outcome_from_db(&outcome_text).ok_or_else(|| invalid_db("invalid zapret outcome"))?;
    let last_test_at: Option<i64> = row.get(7)?;
    // `test_total` is the discriminator, not `last_test_at`: the two are written by the same call,
    // but a zero total is what the column *means* ("no probe measured anything"), so reading the
    // degree's presence from it keeps the rule in one place instead of restating "an observation
    // happened" through a timestamp.
    let answered = u32::try_from(row.get::<_, i64>(9)?).unwrap_or(0);
    let total = u32::try_from(row.get::<_, i64>(10)?).unwrap_or(0);
    let clear_groups_text: String = row.get(11)?;
    let engine_text: String = row.get(12)?;
    let partial_groups_text: String = row.get(13)?;
    let engine = engine_family_from_db(&engine_text)
        .ok_or_else(|| invalid_db("invalid zapret engine family"))?;
    Ok(ZapretStrategySummary {
        id,
        group_id,
        name: row.get(2)?,
        tier,
        platforms: PlatformMask::from_bits_truncate(platform_bits),
        active,
        engine,
        // `test_outcome` is never NULL, but `last_test_at` is: an outcome only counts as an
        // observation once a probe actually ran.
        last_test: last_test_at.map(|_| outcome),
        last_test_at_ms: last_test_at,
        last_test_degree: (total > 0).then(|| ZapretTestDegree {
            answered,
            total,
            clear_groups: group_list_from_db(&clear_groups_text),
            partial_groups: group_list_from_db(&partial_groups_text),
        }),
        update_rev: u64::try_from(row.get::<_, i64>(8)?).unwrap_or_default(),
    })
}

pub(crate) fn row_engine_state(row: &Row<'_>) -> rusqlite::Result<ZapretEngineSnapshot> {
    let active_strategy_id = row.get::<_, Option<String>>(0)?.map(parse_id).transpose()?;
    let engine = row
        .get::<_, Option<String>>(1)?
        .map(|value| engine_from_db(&value).ok_or_else(|| invalid_db("invalid zapret engine")))
        .transpose()?;
    let status_text: String = row.get(4)?;
    let status =
        engine_status_from_db(&status_text).ok_or_else(|| invalid_db("invalid engine status"))?;
    Ok(ZapretEngineSnapshot {
        active_strategy_id,
        engine,
        generation: u64::try_from(row.get::<_, i64>(2)?).unwrap_or_default(),
        pid: row
            .get::<_, Option<i64>>(3)?
            .and_then(|value| u32::try_from(value).ok()),
        status,
        last_error: row.get(5)?,
        updated_at_ms: row.get(6)?,
        last_strategy_id: row.get::<_, Option<String>>(7)?.map(parse_id).transpose()?,
    })
}

/// A group list as it is stored: a comma-separated run of names, empty when the list is empty.
///
/// One encoding for both of a degree's group lists — `test_clear_groups` and
/// `test_partial_groups` — because the two are the same kind of value and differ only in what
/// membership means. A single pair of functions is also what keeps their round trips from drifting
/// apart: there is no second decoder that could accept a shape the first would reject.
///
/// A name containing a comma would not survive the round trip. None can — the names come from
/// `MVP_TARGETS`, and `neko-runtime`'s own test pins them — and a name that did would decode as two
/// groups, which is why the runtime test that pins the target set is the guard for this encoding
/// rather than a note here.
pub(crate) fn group_list_to_db(groups: &[String]) -> String {
    groups.join(",")
}

pub(crate) fn group_list_from_db(value: &str) -> Vec<String> {
    value
        .split(',')
        .filter(|group| !group.is_empty())
        .map(str::to_owned)
        .collect()
}

pub(crate) fn tier_to_db(tier: CapabilityTier) -> &'static str {
    match tier {
        CapabilityTier::ProxyOnly => "proxy_only",
        CapabilityTier::RawSupported => "raw_supported",
        CapabilityTier::RawRequired => "raw_required",
    }
}

pub(crate) fn tier_from_db(value: &str) -> Option<CapabilityTier> {
    match value {
        "proxy_only" => Some(CapabilityTier::ProxyOnly),
        "raw_supported" => Some(CapabilityTier::RawSupported),
        "raw_required" => Some(CapabilityTier::RawRequired),
        _ => None,
    }
}

pub(crate) fn test_outcome_to_db(outcome: TestOutcome) -> &'static str {
    match outcome {
        TestOutcome::Unknown => "unknown",
        TestOutcome::Testing => "testing",
        TestOutcome::Reachable => "reachable",
        TestOutcome::Unreachable => "unreachable",
        TestOutcome::Harmful => "harmful",
        TestOutcome::Error => "error",
        TestOutcome::Unusable => "unusable",
    }
}

pub(crate) fn test_outcome_from_db(value: &str) -> Option<TestOutcome> {
    match value {
        "unknown" => Some(TestOutcome::Unknown),
        "testing" => Some(TestOutcome::Testing),
        "reachable" => Some(TestOutcome::Reachable),
        "unreachable" => Some(TestOutcome::Unreachable),
        "harmful" => Some(TestOutcome::Harmful),
        "error" => Some(TestOutcome::Error),
        "unusable" => Some(TestOutcome::Unusable),
        _ => None,
    }
}

pub(crate) fn engine_to_db(engine: RawEngineKind) -> &'static str {
    match engine {
        RawEngineKind::Winws => "winws",
        RawEngineKind::Nfqws => "nfqws",
        RawEngineKind::Zapretd => "zapretd",
    }
}

pub(crate) fn engine_from_db(value: &str) -> Option<RawEngineKind> {
    match value {
        "winws" => Some(RawEngineKind::Winws),
        "nfqws" => Some(RawEngineKind::Nfqws),
        "zapretd" => Some(RawEngineKind::Zapretd),
        _ => None,
    }
}

/// The `zapret_strategies.engine_family` column, which is [`EngineFamily::column_value`].
///
/// The mapping lives in the domain type and is only *applied* here, so the SQL value and the value a
/// caller sees cannot drift. The tests below pin the round trip.
pub(crate) fn engine_family_to_db(engine: neko_domain::EngineFamily) -> &'static str {
    engine.column_value()
}

pub(crate) fn engine_family_from_db(value: &str) -> Option<neko_domain::EngineFamily> {
    match value {
        "nfqws1" => Some(neko_domain::EngineFamily::Nfqws1),
        "nfqws2" => Some(neko_domain::EngineFamily::Nfqws2),
        _ => None,
    }
}

pub(crate) fn engine_status_to_db(status: ZapretEngineStatus) -> &'static str {
    match status {
        ZapretEngineStatus::Idle => "idle",
        ZapretEngineStatus::Armed => "armed",
        ZapretEngineStatus::Starting => "starting",
        ZapretEngineStatus::Running => "running",
        ZapretEngineStatus::Stopping => "stopping",
        ZapretEngineStatus::Failed => "failed",
    }
}

pub(crate) fn engine_status_from_db(value: &str) -> Option<ZapretEngineStatus> {
    match value {
        "idle" => Some(ZapretEngineStatus::Idle),
        "armed" => Some(ZapretEngineStatus::Armed),
        "starting" => Some(ZapretEngineStatus::Starting),
        "running" => Some(ZapretEngineStatus::Running),
        "stopping" => Some(ZapretEngineStatus::Stopping),
        "failed" => Some(ZapretEngineStatus::Failed),
        _ => None,
    }
}

pub(crate) fn asset_kind_to_db(kind: neko_domain::AssetKind) -> &'static str {
    match kind {
        neko_domain::AssetKind::Hostlist => "hostlist",
        neko_domain::AssetKind::Ipset => "ipset",
        neko_domain::AssetKind::Payload => "payload",
    }
}

pub(crate) fn asset_source_to_db(source: neko_domain::AssetSource) -> &'static str {
    match source {
        neko_domain::AssetSource::CatalogPack => "catalog_pack",
        neko_domain::AssetSource::CustomInline => "custom_inline",
        neko_domain::AssetSource::Imported => "imported",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_columns_never_reach_for_the_full_ir() {
        for forbidden in ["ir_json", "provenance_json", "spec_json"] {
            assert!(
                !ZAPRET_SUMMARY_COLUMNS.contains(forbidden),
                "{forbidden} must not be part of the compact summary query"
            );
        }
    }

    #[test]
    fn enum_encodings_round_trip_and_match_the_schema_checks() {
        for tier in [
            CapabilityTier::ProxyOnly,
            CapabilityTier::RawSupported,
            CapabilityTier::RawRequired,
        ] {
            assert_eq!(tier_from_db(tier_to_db(tier)), Some(tier));
        }
        for outcome in [
            TestOutcome::Unknown,
            TestOutcome::Testing,
            TestOutcome::Reachable,
            TestOutcome::Unreachable,
            TestOutcome::Harmful,
            TestOutcome::Error,
            TestOutcome::Unusable,
        ] {
            assert_eq!(
                test_outcome_from_db(test_outcome_to_db(outcome)),
                Some(outcome)
            );
        }
        for engine in [
            RawEngineKind::Winws,
            RawEngineKind::Nfqws,
            RawEngineKind::Zapretd,
        ] {
            assert_eq!(engine_from_db(engine_to_db(engine)), Some(engine));
        }
        for status in [
            ZapretEngineStatus::Idle,
            ZapretEngineStatus::Armed,
            ZapretEngineStatus::Starting,
            ZapretEngineStatus::Running,
            ZapretEngineStatus::Stopping,
            ZapretEngineStatus::Failed,
        ] {
            assert_eq!(
                engine_status_from_db(engine_status_to_db(status)),
                Some(status)
            );
        }
        for family in [
            neko_domain::EngineFamily::Nfqws1,
            neko_domain::EngineFamily::Nfqws2,
        ] {
            assert_eq!(
                engine_family_from_db(engine_family_to_db(family)),
                Some(family)
            );
        }
        assert_eq!(
            engine_family_to_db(neko_domain::EngineFamily::Nfqws1),
            "nfqws1"
        );
        assert_eq!(
            engine_family_to_db(neko_domain::EngineFamily::Nfqws2),
            "nfqws2"
        );
        assert_eq!(engine_family_from_db("nonsense"), None);
        assert_eq!(tier_from_db("nonsense"), None);
        assert_eq!(engine_from_db("nonsense"), None);
    }

    #[test]
    fn search_key_is_the_lowercased_trimmed_name() {
        assert_eq!(search_key("  General ALT11 "), "general alt11");
    }

    /// The group list is a comma-separated run, and the empty list is the empty string rather than a
    /// one-element list holding nothing — which is what `split` would produce if the filter were
    /// dropped, and would render as a badge for a group named "".
    #[test]
    fn group_list_round_trip_and_an_empty_list_stays_empty() {
        let groups = vec!["Discord".to_owned(), "YouTube".to_owned()];
        assert_eq!(group_list_to_db(&groups), "Discord,YouTube");
        assert_eq!(group_list_from_db("Discord,YouTube"), groups);
        assert_eq!(group_list_from_db(""), Vec::<String>::new());
        assert_eq!(group_list_to_db(&[]), "");
        // A trailing separator is what a naive join on a partially-cleared list would leave.
        assert_eq!(group_list_from_db("Discord,"), vec!["Discord".to_owned()]);
    }
}
