//! The log clock's offset: the machine's timezone, read once.
//!
//! # Why this module exists
//!
//! [`crate::render::format_log_clock`] prints the time of day of a `PublicLogEntry::at_ms`, and
//! `at_ms` is an **epoch instant** — the same number in Moscow as in Lisbon. Printing its time of day
//! directly is printing `UTC`, so every reader outside `UTC` had to subtract their own timezone on
//! every line, which is arithmetic an interface is supposed to do.
//!
//! # Why one number and not a table of changes
//!
//! A zone is a table of changes, and the exact answer for an arbitrary instant is the offset in force
//! *at that instant*. The log, though, is a live tail: every line on screen is seconds or minutes
//! old, so one offset — the machine's, now — is the right one for all of them. Asking per line would
//! put a platform lookup on the draw path for a difference no reader could see. The one case this
//! simplifies is a session left running across a daylight-saving change, and that resolves on the
//! next start.
//!
//! # Why `chrono`
//!
//! `std` has no local clock at all, and `unsafe_code` is forbidden workspace-wide, so the platform
//! calls (`localtime_r` on Unix, the timezone APIs on Windows) cannot be made directly — the
//! alternative is two hand-written per-platform readers, maintained by hand, for a clock that is not
//! a critical feature. One standard crate is cheaper to own than that; see the note beside `chrono`
//! in the workspace manifest. It is also what makes this work on Windows, which a hand-written
//! `/etc/localtime` reader never could.
//!
//! # Failure is `UTC`
//!
//! If the platform will not name an offset — a container with no zone, a stripped-down build —
//! `chrono` answers `UTC`, which is `0`: the clock the log printed before this module existed, and
//! never a number invented from a half-read file.

use std::sync::OnceLock;

/// The offset in seconds east of `UTC`, read once per process.
static OFFSET: OnceLock<i64> = OnceLock::new();

/// The machine's offset from `UTC`, in seconds.
///
/// Read on the first call and kept, because the zone is a fact about the machine rather than about
/// the instant, and the draw path has a budget to keep.
pub(crate) fn local_offset_seconds() -> i64 {
    *OFFSET.get_or_init(|| i64::from(chrono::Local::now().offset().local_minus_utc()))
}

/// An epoch instant as the machine's wall-clock date and time, `YYYY-MM-DD HH:MM`.
///
/// A group row has one unit of space for "when the tester last ran", and a date is what lets the
/// reader place it against everything else they did that day. `format` builds the string from the
/// same fixed offset [`local_offset_seconds`] already read, so the draw path does not look the zone
/// up per row. An unrepresentable instant degrades to `—` rather than panicking or inventing a
/// date.
pub(crate) fn format_local_datetime(at_ms: i64) -> String {
    let offset = i32::try_from(local_offset_seconds()).unwrap_or(0);
    let Some(offset) = chrono::FixedOffset::east_opt(offset) else {
        return "—".to_owned();
    };
    let Some(instant) = chrono::DateTime::from_timestamp_millis(at_ms) else {
        return "—".to_owned();
    };
    instant
        .with_timezone(&offset)
        .format("%Y-%m-%d %H:%M")
        .to_string()
}

/// Reads the offset before the first frame, so that no frame is the first to touch the platform
/// (`R-05`).
pub(crate) fn warm() {
    let _ = local_offset_seconds();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real zone, not a nonsense: `UTC-12` to `UTC+14` is everything the world actually uses.
    ///
    /// Machine-dependent by nature — it asserts the answer is *a timezone*, which is all that can be
    /// pinned without deciding which zone CI happens to sit in.
    #[test]
    fn the_offset_is_a_plausible_timezone() {
        let offset = local_offset_seconds();
        assert!(
            (-43_200..=50_400).contains(&offset),
            "{offset} is a timezone"
        );
    }

    /// Kept, not re-read: every line of a frame gets the same answer.
    #[test]
    fn the_offset_is_read_once() {
        assert_eq!(local_offset_seconds(), local_offset_seconds());
    }

    /// The date is the machine's, not `UTC`, and the epoch is the known instant every zone agrees
    /// on modulo its offset. The assertion pins the shape rather than the zone, for the reason the
    /// offset test does.
    #[test]
    fn a_datetime_is_the_local_wall_clock_at_that_instant() {
        let text = format_local_datetime(0);
        assert_eq!(text.len(), 16, "{text}");
        assert_eq!(&text[4..5], "-", "{text}");
        assert_eq!(&text[7..8], "-", "{text}");
        assert_eq!(&text[10..11], " ", "{text}");
        assert_eq!(&text[13..14], ":", "{text}");

        // `UTC+0` is the one zone where the epoch's clock is pinned.
        if local_offset_seconds() == 0 {
            assert_eq!(text, "1970-01-01 00:00");
        }
    }
}
