//! The one block of distribution ports, and every port derived from it.
//!
//! # Why this module exists
//!
//! nekotui hands a client exactly two kinds of address: the **Primary** — the port the user points an
//! application at — and an **AUX** channel, which is one of a bounded run of ports above it. A zapret
//! exit publishes on an AUX port too (`ADR-0047`), so the run is a single namespace with two writers
//! rather than a range per subsystem.
//!
//! That is one *block*, and it was written down as four unrelated numbers: the configuration's
//! `socks_port` (2080), the runtime's AUX search (which derives from it correctly), the exit pool's
//! `HOST_PORT_BASE` (2081, a literal) and the hotkey mapping built on top of that literal. The two
//! literals are why the block could not move: setting `socks_port = 3055` moved the runtime's AUX
//! listeners to 3056 while every zapret exit stayed on 2081, and nothing failed loudly — the product
//! simply published two subsystems into two different pools.
//!
//! So the base port has **one** definition, here, and everything else is a function of it. Nothing in
//! this module performs I/O: [`BASE_PORT_ENV`] is the *name* of the variable a launcher sets, and
//! reading it is the caller's business (`neko_platform::AppConfig::load_or_create`).
//!
//! # The shape of the block
//!
//! ```text
//!   base          base + 1                base + AUX_SLOTS        base + AUX_SLOTS + 1
//!     │              │                          │                            │
//!     ▼              ▼                          ▼                            ▼
//!   Primary      AUX slot 1   …   AUX slot n   AUX slot 15              WARP sidecar
//!    2080          2081                          2095                       2096
//! ```
//!
//! [`AUX_SLOTS`] is fifteen because that is how many AUX channels the runtime model can hold: a plan is
//! at most sixteen connections, one of which may be the Primary (`DesiredRuntime::normalize`). The
//! number is stated once here and the model's own ceiling is expressed in terms of it, so the pool and
//! the model cannot drift apart.
//!
//! The WARP sidecar sits **one above** the run rather than inside it, and the reason is ownership, not
//! spacing. An AUX port is handed out by the pool to whatever asks ([`aux_port`] has no owner), while
//! the sidecar's port is named by the group `WARP`'s single SOCKS row and has to mean the same thing in
//! every plan that ever contains that row. If it came out of the pool, two runtimes with two sidecars
//! could publish two different ports under one row's name and the row would resolve to whichever answer
//! arrived last. So the block reserves exactly one number above the run for it: not configurable, not
//! allocated, derived — like everything else here, from the base (`ADR-0078` decision 8).

/// The base port a fresh installation uses: the Primary's listener.
///
/// Every other distribution port is derived from a base, and this is the base an installation that has
/// never been configured gets. It is not a special case anywhere: a configured base is the same number
/// arriving from a different place.
pub const DEFAULT_BASE_PORT: u16 = 2080;

/// How many AUX channels the block holds.
///
/// Fifteen, and the runtime model is the reason: a plan carries at most sixteen connections, one of
/// which may hold the Primary role, so an installation can never need a sixteenth AUX slot. A wider
/// block would not add a channel the model can express — it would only hide a leak.
pub const AUX_SLOTS: u16 = 15;

/// The number of ports above the base the block covers — [`AUX_SLOTS`] minus one.
///
/// The same quantity the allocators want, since a bounded search of `span` ports from the first AUX
/// port reaches the last one.
pub const AUX_SPAN: u16 = AUX_SLOTS - 1;

/// The environment variable that moves the block for one run.
///
/// Read once, at startup, by the binary that is about to own a runtime — before any port is chosen, so
/// the runtime, the exit allocator and the hotkey mapping all resolve the same block. It is **not**
/// persisted: a launcher flag is not a configuration change, and writing it back would turn a one-off
/// into the installation's permanent setting.
pub const BASE_PORT_ENV: &str = "NEKOTUI_BASE_PORT";

/// The Primary's port for `base`.
///
/// The identity function, and named anyway: "the Primary listens on the base" is a statement about the
/// block, and a reader looking for where the Primary's port comes from should find an answer rather
/// than an unexplained use of the base.
#[must_use]
pub const fn primary_port(base: u16) -> u16 {
    base
}

/// The first AUX port for `base` — the slot `shift+1` names.
#[must_use]
pub const fn first_aux_port(base: u16) -> u16 {
    base.saturating_add(1)
}

/// The last AUX port for `base`.
#[must_use]
pub const fn last_aux_port(base: u16) -> u16 {
    base.saturating_add(AUX_SLOTS)
}

/// The port AUX slot `slot` maps to, or `None` when there is no such slot.
///
/// `slot` is 1-based, because that is how the AUX hotkeys are numbered: `shift+1` is the first slot, and
/// it is [`first_aux_port`]. Slot 0 does not exist, and neither does a slot past [`AUX_SLOTS`] — a
/// caller that has a digit from the keyboard must be able to ask the question and be told "no" rather
/// than be handed a port outside the block.
#[must_use]
pub const fn aux_port(base: u16, slot: u16) -> Option<u16> {
    if slot == 0 || slot > AUX_SLOTS {
        return None;
    }
    Some(base.saturating_add(slot))
}

/// The AUX block for `base`, as a range.
#[must_use]
pub fn aux_range(base: u16) -> std::ops::RangeInclusive<u16> {
    first_aux_port(base)..=last_aux_port(base)
}

/// Whether `port` is one of `base`'s AUX ports.
#[must_use]
pub fn is_aux_port(base: u16, port: u16) -> bool {
    (first_aux_port(base)..=last_aux_port(base)).contains(&port)
}

/// The port WARP's sidecar publishes on for `base`.
///
/// One above the last AUX slot, and therefore outside the pool by construction rather than by
/// convention: [`is_aux_port`] is false for it, the allocator in `neko-runtime::ports` never hands it
/// out, and nothing in the AUX path can collide with it. `MAX_BASE_PORT` is derived so that this
/// function cannot overflow the `u16` the whole block is expressed in.
#[must_use]
pub const fn warp_port(base: u16) -> u16 {
    base.saturating_add(AUX_SLOTS).saturating_add(1)
}

/// The largest base port that still leaves room for the whole block.
///
/// A base above this would push the WARP port past `u16::MAX`, and a block that wraps is worse than a
/// block that is refused: the ports would silently become low numbers another service owns. The ceiling
/// is therefore the base whose **WARP** port is `u16::MAX`, which is one lower than it was before WARP
/// joined the block — a change to a constant that every launcher already consults, made here rather
/// than in each of them.
pub const MAX_BASE_PORT: u16 = u16::MAX - AUX_SLOTS - 1;

/// Parse a base port as a launcher writes it.
///
/// # Errors
///
/// A message naming what was wrong, so the binary can print it and refuse to start rather than fall
/// back to the default: a user who asked for 3055 and silently got 2080 would be reading the wrong
/// ports off a working screen, which is the failure this whole module exists to prevent.
pub fn parse_base_port(raw: &str) -> Result<u16, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("{BASE_PORT_ENV} is empty"));
    }
    let port: u16 = trimmed
        .parse()
        .map_err(|_| format!("{BASE_PORT_ENV}={trimmed} is not a port number"))?;
    if port == 0 {
        return Err(format!("{BASE_PORT_ENV}=0 is not a usable port"));
    }
    if port > MAX_BASE_PORT {
        return Err(format!(
            "{BASE_PORT_ENV}={port} leaves no room for the {AUX_SLOTS} AUX ports and the WARP port \
             above it (the largest usable base is {MAX_BASE_PORT})"
        ));
    }
    Ok(port)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The block is the whole point: the base is the Primary, and the AUX ports start immediately above
    /// it and run for exactly [`AUX_SLOTS`] numbers.
    #[test]
    fn the_block_is_the_primary_and_the_slots_above_it() {
        assert_eq!(primary_port(DEFAULT_BASE_PORT), 2080);
        assert_eq!(first_aux_port(DEFAULT_BASE_PORT), 2081);
        assert_eq!(last_aux_port(DEFAULT_BASE_PORT), 2095);
        assert_eq!(aux_port(DEFAULT_BASE_PORT, 1), Some(2081));
        assert_eq!(aux_port(DEFAULT_BASE_PORT, AUX_SLOTS), Some(2095));
        assert_eq!(aux_range(DEFAULT_BASE_PORT).count(), usize::from(AUX_SLOTS));
        assert!(is_aux_port(DEFAULT_BASE_PORT, 2081));
        assert!(!is_aux_port(DEFAULT_BASE_PORT, 2080));
        assert!(!is_aux_port(DEFAULT_BASE_PORT, 2096));
    }

    /// The report this module answers: moving the base moves *everything*. The example is the one the
    /// user gave — set the Primary to 3055 and the first AUX is 3056, whichever subsystem asks.
    #[test]
    fn moving_the_base_moves_the_whole_block() {
        assert_eq!(primary_port(3055), 3055);
        assert_eq!(aux_port(3055, 1), Some(3056));
        assert_eq!(aux_port(3055, AUX_SLOTS), Some(3070));
        assert_eq!(aux_range(3055), 3056..=3070);
        // And the two ends are far enough apart that no port of one block is a port of the other, which
        // is what makes "the pools drifted" visible rather than a silent double-bind.
        assert!(!is_aux_port(DEFAULT_BASE_PORT, first_aux_port(3055)));
    }

    #[test]
    fn the_warp_port_sits_above_the_run_and_outside_it() {
        // The default block's exact numbers, so a change to any of them has to be made here on purpose.
        assert_eq!(warp_port(DEFAULT_BASE_PORT), 2096);
        assert_eq!(warp_port(3055), 3071);
        // The property the offset exists for: the pool can neither hand this port out nor accept it as
        // one of its own, so a sidecar and an AUX listener cannot be the same socket.
        assert!(!is_aux_port(
            DEFAULT_BASE_PORT,
            warp_port(DEFAULT_BASE_PORT)
        ));
        assert!(!is_aux_port(3055, warp_port(3055)));
        assert_eq!(
            Some(
                warp_port(DEFAULT_BASE_PORT)
                    .checked_sub(1)
                    .expect("above the run")
            ),
            aux_port(DEFAULT_BASE_PORT, AUX_SLOTS),
            "the WARP port is immediately above the last slot, not somewhere else in the block"
        );
        // And a block for one base never overlaps a block for another, which is the property that made
        // "the pools drifted" visible rather than a silent double-bind.
        assert!(!is_aux_port(DEFAULT_BASE_PORT, warp_port(3055)));
    }

    #[test]
    fn the_block_leaves_room_for_the_warp_port_too() {
        // The ceiling is now the base whose WARP port is `u16::MAX`; the AUX run alone would have
        // allowed one more, and a base one higher would wrap the WARP port to a low number that some
        // unrelated service owns.
        assert_eq!(warp_port(MAX_BASE_PORT), u16::MAX);
        assert_eq!(last_aux_port(MAX_BASE_PORT), u16::MAX - 1);
        assert!(parse_base_port(&(MAX_BASE_PORT + 1).to_string()).is_err());
        // The shipped default is nowhere near either ceiling — and saying so by comparing the two exact
        // numbers above is stronger than comparing the base to the ceiling, which is a tautology over
        // two constants.
        // Saturation rather than wrapping, as for every other derivation here: a base a caller invented
        // cannot produce a port below it, and `parse_base_port` is the first line of defence.
        assert_eq!(warp_port(u16::MAX), u16::MAX);
    }

    #[test]
    fn slot_numbers_are_one_based_and_bounded() {
        assert_eq!(aux_port(DEFAULT_BASE_PORT, 0), None, "slots are 1-based");
        assert_eq!(aux_port(DEFAULT_BASE_PORT, AUX_SLOTS + 1), None);
    }

    #[test]
    fn a_base_leaves_room_for_the_block() {
        assert_eq!(parse_base_port("3055"), Ok(3055));
        assert_eq!(parse_base_port(" 2080 "), Ok(2080));
        assert!(parse_base_port("").is_err());
        assert!(parse_base_port("0").is_err());
        assert!(parse_base_port("http").is_err());
        assert!(parse_base_port("70000").is_err());
        // The last usable base is the one whose **WARP** port is `u16::MAX`, so its last AUX port is one
        // below: the block is base + AUX run + WARP, and the ceiling covers all of it.
        assert_eq!(last_aux_port(MAX_BASE_PORT), u16::MAX - 1);
        assert!(parse_base_port(&(MAX_BASE_PORT + 1).to_string()).is_err());
    }

    /// The arithmetic saturates rather than wrapping, so a base a caller invented cannot produce a port
    /// below it. `parse_base_port` refuses such a base, and this is the second line of defence for a
    /// value that arrived some other way.
    #[test]
    fn the_derivations_saturate_rather_than_wrap() {
        assert_eq!(last_aux_port(u16::MAX), u16::MAX);
        assert_eq!(aux_port(u16::MAX, AUX_SLOTS), Some(u16::MAX));
    }
}
