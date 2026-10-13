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
}
