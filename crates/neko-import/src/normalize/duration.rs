//! Duration literals the engine accepts, kept out of `normalize.rs` to stay under its size gate.
//!
//! Only the AnyTLS client tuning uses this today. The rule is one positive number plus one unit,
//! which is what share links and vpnctl emit; a compound Go duration (`1m30s`) is valid Go but not
//! a shape these fields are written in, and accepting it would make the written value differ from
//! the read one.

use neko_domain::ImportWarning;

/// Trim an optional duration literal and drop it when the runtime would refuse it.
///
/// A value the engine cannot parse would stop the whole configuration from loading, so it is
/// removed with a warning instead; every unset AnyTLS tuning field keeps the runtime default.
pub(super) fn normalize_duration_field(
    value: &mut Option<String>,
    label: &str,
    warnings: &mut Vec<ImportWarning>,
) {
    let Some(raw) = value.as_mut() else {
        return;
    };
    let trimmed = raw.trim();
    let valid = trimmed
        .find(|ch: char| !ch.is_ascii_digit() && ch != '.')
        .is_some_and(|index| {
            let (number, unit) = trimmed.split_at(index);
            !number.is_empty()
                && number.parse::<f64>().is_ok_and(|n| n > 0.0)
                && matches!(unit, "ns" | "us" | "µs" | "ms" | "s" | "m" | "h")
        });
    if valid {
        *raw = trimmed.to_owned();
    } else {
        warnings.push(ImportWarning {
            code: "warn_anytls_duration".into(),
            message: format!(
                "dropped AnyTLS {label}: the value is not a duration the runtime accepts"
            ),
        });
        *value = None;
    }
}
