//! The snapshot layer's texts — pure functions from the DTOs to the strings the interface prints
//! (snapshot handbook §13.5, §13.6; rule `B-4`).
//!
//! # Why a module of its own
//!
//! No `Client`, no `UiState`, no I/O: every function here takes a DTO the daemon sent and returns a
//! `String`. That is what makes the four modals' bodies testable without a backend, and it is the
//! same contract [`crate::chain_view`] has for chain. The bodies are composed **when the key is
//! pressed**, from the snapshot the press was made against, so a modal cannot rewrite its own text
//! under the user's cursor — the rule `ChainPrompt` already follows.
//!
//! # The language
//!
//! English, like every other string in the TUI. The handbook's §13.5 drafts these in Russian; the
//! drafts are the *content* (which facts are named, and in what order), not the spelling.

use neko_domain::{
    ChainOutcome, LayerPreview, LayerSummary, RestorePlan, RestoreRefusal, RestoreVerdict,
    RuntimeSnapshot, SkipReason, Skipped,
};
// `write!`/`writeln!` into a `String` rather than `push_str(&format!(..))`: the same text with one
// allocation instead of two per line, and clippy's `format_push_string` is right about it.
use std::fmt::Write as _;

/// The title of the "a snapshot is already saved" confirmation.
pub const SAVE_CONFIRM_TITLE: &str = " Replace the saved snapshot? ";
/// The title of the restore confirmation, complete or partial.
pub const RESTORE_CONFIRM_TITLE: &str = " Restore the snapshot? ";
/// The title of the "there is nothing to restore" modal.
pub const NO_SNAPSHOT_TITLE: &str = " No snapshot ";
/// The title of the refusal modal.
pub const REFUSED_TITLE: &str = " Restore impossible ";

/// `on`/`off`, the one spelling the flags use in every line here.
fn on_off(value: bool) -> &'static str {
    if value { "on" } else { "off" }
}

/// One saved state, as one line.
///
/// An empty snapshot reads as "nothing is up" rather than as a list of zeroes: `§7.2` makes the
/// empty state legal and useful, and "0 AUX, 0 zapret" makes the user count instead of read.
#[must_use]
pub fn summary_line(summary: &LayerSummary) -> String {
    if summary.primary_name_hint.is_none() && summary.aux_count == 0 && summary.zapret_count == 0 {
        return "nothing is up".to_owned();
    }
    let mut parts: Vec<String> = Vec::new();
    parts.push(match summary.primary_name_hint.as_deref() {
        Some(name) => format!("primary {name}"),
        None => "no primary".to_owned(),
    });
    if summary.aux_count > 0 {
        parts.push(format!("{} AUX", summary.aux_count));
    }
    if summary.zapret_count > 0 {
        parts.push(format!("zapret {}", summary.zapret_count));
    }
    parts.push(format!("chain {}", on_off(summary.chain)));
    parts.push(format!("socks {}", on_off(summary.socks)));
    if summary.tun {
        parts.push("TUN".to_owned());
    }
    if summary.system_proxy {
        parts.push("system proxy".to_owned());
    }
    parts.join(" · ")
}

/// What the runtime holds **right now**, in the same shape [`summary_line`] uses.
///
/// Read from the applied snapshot rather than from the intent, because the question the "replace?"
/// modal answers is "what am I about to save" — and what a capture records is the plan, which on a
/// running machine is the applied set.
#[must_use]
pub fn current_line(runtime: &RuntimeSnapshot) -> String {
    let connections = &runtime.applied.connections;
    let primary = connections
        .iter()
        .find(|connection| connection.primary)
        .map(|connection| connection.server_id.to_string());
    let aux = connections
        .iter()
        .filter(|connection| !connection.primary)
        .count();
    if connections.is_empty() && runtime.applied.chain.is_none() {
        return "nothing is up".to_owned();
    }
    let mut parts: Vec<String> = Vec::new();
    parts.push(match primary {
        Some(id) => format!("primary {id}"),
        None => "no primary".to_owned(),
    });
    if aux > 0 {
        parts.push(format!("{aux} AUX"));
    }
    parts.push(format!("chain {}", on_off(runtime.applied.chain.is_some())));
    parts.join(" · ")
}

/// The capture time as a sentence: how long ago, with the UTC stamp beside it.
///
/// A relative "2 h ago" is what a user reads; the stamp is what makes it checkable against the log
/// a day later. The date is computed rather than pulled from a dependency — the interface has no
/// time crate, and one date is not worth one.
#[must_use]
pub fn saved_when(saved_at_ms: i64, now_ms: i64) -> String {
    let relative = match now_ms.saturating_sub(saved_at_ms) {
        delta if delta < 60_000 => "just now".to_owned(),
        delta if delta < 3_600_000 => format!("{} min ago", delta / 60_000),
        delta if delta < 86_400_000 => format!("{} h ago", delta / 3_600_000),
        delta => format!("{} d ago", delta / 86_400_000),
    };
    format!("{relative} ({})", utc_stamp(saved_at_ms))
}

/// `1970-01-01 00:00`-relative seconds as `YYYY-MM-DD HH:MM UTC`.
fn utc_stamp(saved_at_ms: i64) -> String {
    let secs = saved_at_ms.div_euclid(1000);
    let (year, month, day) = civil_from_days(secs.div_euclid(86_400));
    let secs_of_day = secs.rem_euclid(86_400);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
        secs_of_day / 3600,
        (secs_of_day % 3600) / 60
    )
}

/// Days since the epoch to a civil `(year, month, day)` — Howard Hinnant's algorithm, the same one
/// `date`'s libraries use, because a leap-year rule improvised here is a bug with a date on it.
///
/// The two `as u32` casts are the algorithm's own narrowing: the day is 1..=31 and the month 1..=12
/// by construction, both provable from the ranges of `mp` (0..=11) and `day_of_year` (0..=365). A
/// `try_from` here would need a fallback that is either a panic in dress or a silent wrong date —
/// the cast states the invariant, and `the_capture_time_reads_back_known_dates` pins it.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let year_of_era = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = doe - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

fn now_ms() -> i64 {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    i64::try_from(millis).unwrap_or(i64::MAX)
}

/// The body of the "replace the saved snapshot?" confirmation (`§13.5`).
#[must_use]
pub fn save_confirm_body(existing: &LayerSummary, runtime: &RuntimeSnapshot) -> String {
    format!(
        "SAVING: STATE > DB\n\n\
         A snapshot is already saved, {}:\n  {}\n\n\
         Replace it with the current state:\n  {}\n\n\
         Enter / F2  replace\nEsc        cancel",
        saved_when(existing.saved_at_ms, now_ms()),
        summary_line(existing),
        current_line(runtime)
    )
}

/// The body of the "there is nothing to restore" modal (`§13.5`).
#[must_use]
pub fn no_snapshot_body() -> String {
    "There is no snapshot.\n\nSave the current state first with Shift+F.\n\nEnter / Esc  close"
        .to_owned()
}

/// The body of the restore confirmation (`§13.5`), complete or partial.
///
/// The partial case names every skipped element **and its reason**, which is the whole difference
/// between the two prompts: a restore that will drop half the snapshot and does not say so is the
/// silent surprise the handbook's §8 exists to prevent.
#[must_use]
pub fn restore_confirm_body(preview: &LayerPreview) -> String {
    let RestoreVerdict::Ready(plan) = &preview.verdict else {
        // A refusal never reaches this prompt; the caller shows the refusal modal instead.
        return refusal_body_of(&preview.verdict);
    };
    // The header is the owner's spelling (`§13.5`): what this modal is about to do, and in which
    // direction — a save writes the state into the database, a restore reads it back out. Uppercase
    // and first, because the two confirmations differ by one word otherwise.
    let mut body = String::new();
    let _ = writeln!(body, "RESTORING: DB > STATE\n");
    let _ = writeln!(
        body,
        "The snapshot was captured {}.",
        saved_when(preview.summary.saved_at_ms, now_ms())
    );
    if plan.skipped.is_empty() && plan.warnings.is_empty() {
        let _ = write!(
            body,
            "Every current connection will be replaced by the restored set:\n  {}\n\nContinue?\n",
            plan_line(plan)
        );
    } else {
        if !plan.skipped.is_empty() {
            body.push_str("Some elements of the snapshot are gone and will be skipped:\n");
            for entry in &plan.skipped {
                let _ = writeln!(body, "  • {}: {}", skipped_name(entry), reason_text(entry));
            }
            body.push('\n');
        }
        for warning in &plan.warnings {
            let _ = writeln!(body, "  ! {}", warning.text());
        }
        // "Restore the rest" is the question a **loss** asks, and only a loss: with nothing gone
        // there is nothing to restore the rest of, and asking it over a plan that will raise
        // everything tells the user a part was dropped. A warning is not a loss (`ADR-0149`).
        let question = if plan.skipped.is_empty() {
            "Continue?"
        } else {
            "Restore the rest?"
        };
        let _ = write!(
            body,
            "Every current connection will be replaced. {question}\n  {}\n",
            plan_line(plan)
        );
    }
    body.push_str("\nEnter / F2  restore\nEsc        cancel");
    body
}

/// The one-line composition of a plan.
#[must_use]
pub fn plan_line(plan: &RestorePlan) -> String {
    let mut parts: Vec<String> = Vec::new();
    parts.push(match &plan.primary {
        Some(member) => format!("primary {}", member.server_name_hint),
        None => "no primary".to_owned(),
    });
    if !plan.aux.is_empty() {
        let names: Vec<&str> = plan
            .aux
            .iter()
            .map(|member| member.server_name_hint.as_str())
            .collect();
        parts.push(format!("{} AUX ({})", names.len(), names.join(", ")));
    }
    if !plan.zapret.is_empty() {
        parts.push(format!("zapret {}", plan.zapret.len()));
    }
    parts.push(match plan.chain {
        ChainOutcome::On => "chain on".to_owned(),
        ChainOutcome::NotRestored => "chain not restored".to_owned(),
        ChainOutcome::Off => "chain off".to_owned(),
    });
    if plan.tun {
        parts.push("TUN".to_owned());
    }
    if plan.system_proxy {
        parts.push("system proxy".to_owned());
    }
    parts.join(" · ")
}

/// The body of the refusal modal (`§13.5`).
#[must_use]
pub fn refusal_body(refusal: &RestoreRefusal) -> String {
    format!(
        "The snapshot cannot be restored: {}.\n\nEnter / Esc  close",
        refusal_sentence(refusal)
    )
}

/// The refusal as one sentence, without the modal's framing.
///
/// One sentence, and it is the *same* sentence the daemon puts in the error's `detail`
/// (`neko_control::layer::refusal_text`) — so the HTTP answer and the modal cannot disagree about
/// what went wrong. This copy exists because the TUI cannot reach the control crate's private
/// module, and it is a translation of the DTO rather than of the message: `RestoreRefusal` is a
/// `neko-domain` type, so nothing here depends on the daemon's spelling.
#[must_use]
pub fn refusal_sentence(refusal: &RestoreRefusal) -> String {
    match refusal {
        RestoreRefusal::UnknownSchema { found } => format!(
            "the snapshot was created by a newer version of the application (schema {found})"
        ),
        RestoreRefusal::CorruptLayer { reason } => {
            format!("the snapshot is corrupt and cannot be used ({reason})")
        }
        RestoreRefusal::PrimaryMissingForChain { name_hint } => {
            let name = if name_hint.is_empty() {
                "the primary".to_owned()
            } else {
                format!("primary \"{name_hint}\"")
            };
            format!(
                "the snapshot was saved with the chain on and its entry point is gone: {name} is \
                 missing, and the chain cannot be restored without it"
            )
        }
    }
}

/// The refusal of a verdict, for the caller that has a verdict rather than a refusal.
fn refusal_body_of(verdict: &RestoreVerdict) -> String {
    match verdict {
        RestoreVerdict::Refused(refusal) => refusal_body(refusal),
        RestoreVerdict::Ready(plan) => plan_line(plan),
    }
}

/// The name of one skipped element, for the partial prompt.
#[must_use]
pub fn skipped_name(entry: &Skipped) -> String {
    match entry {
        Skipped::Primary { name_hint, .. } => format!("primary {name_hint}"),
        Skipped::Aux { name_hint, .. } => name_hint.clone(),
        Skipped::Mega { name_hint, .. } => format!("mega {name_hint}"),
        Skipped::Exit { strategy, .. } => format!("zapret {strategy}"),
        Skipped::Tun { .. } => "TUN".to_owned(),
        Skipped::SystemProxy { .. } => "system proxy".to_owned(),
        Skipped::Chain { .. } => "chain".to_owned(),
    }
}

/// Why one element is skipped, in words (`§13.5`).
#[must_use]
pub fn reason_text(entry: &Skipped) -> String {
    let reason = match entry {
        Skipped::Primary { reason, .. }
        | Skipped::Aux { reason, .. }
        | Skipped::Mega { reason, .. }
        | Skipped::Exit { reason, .. }
        | Skipped::Tun { reason }
        | Skipped::SystemProxy { reason }
        | Skipped::Chain { reason } => reason,
    };
    reason_sentence(reason)
}

/// The sentence for one [`SkipReason`].
#[must_use]
pub fn reason_sentence(reason: &SkipReason) -> String {
    match reason {
        SkipReason::ServerGone => "the server is no longer in any group".to_owned(),
        SkipReason::StrategyGone => "the strategy is no longer in the catalog".to_owned(),
        // The command is `neko_domain::skip_remedy`'s, not a second copy: the confirmation and the
        // outcome line must name the same thing, and the sentence is platform-specific once.
        SkipReason::ContainerMissing => format!(
            "no zapret container runtime answers: {}",
            neko_domain::skip_remedy(reason).unwrap_or_default()
        ),
        SkipReason::Unsupported { protocol_hint } => {
            format!("{protocol_hint} cannot run through a chain")
        }
        SkipReason::ChainNotRestored => {
            "the chain was not restored: it is waiting for verification, and a member that dials \
             through it is skipped with it"
                .to_owned()
        }
        SkipReason::ChainTunDisabled => "TUN is not restored together with the chain".to_owned(),
        SkipReason::ChainNoAuxLeft => "no AUX member could join the chain".to_owned(),
        SkipReason::NeedsPrimary => "there is no primary to serve it".to_owned(),
        SkipReason::TunChannelGone => {
            "the AUX channel the TUN was attached to was not restored".to_owned()
        }
        SkipReason::MegaParentGone => {
            "the AUX channel this third level enters through was not restored".to_owned()
        }
        SkipReason::PortBusy { port } => format!("port {port} is taken by another process"),
        // The daemon cannot ask for a password (`Prompt::Never`), so a restore that reached this
        // reason was silent by construction. The sentence names the command instead: the reader's
        // key press is the one place the authorization can actually be granted (iteration 66).
        SkipReason::NotAuthorized => format!(
            "TUN needs the privileged helper: {}",
            neko_domain::skip_remedy(reason).unwrap_or_default()
        ),
        SkipReason::ExternallyModified => {
            "the system proxy was changed by something else".to_owned()
        }
        SkipReason::StartFailed => "the exit could not be started".to_owned(),
        SkipReason::SystemProxyFailed => "the system proxy could not be enabled".to_owned(),
        SkipReason::WarpSidecarFailed => "its WARP sidecar could not be started".to_owned(),
    }
}

// A warning's sentence is `LayerWarning::text` in `neko-domain`, not a second copy here: the
// confirmation prints what the restore *will* do and the outcome prints what it *did*, and the two
// have to spell the same fact the same way.

#[cfg(test)]
mod tests;
