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
//!   base          base + 1                base + AUX_SLOTS
//!     │              │                          │
//!     ▼              ▼                          ▼
//!   Primary      AUX slot 1   …   AUX slot n   AUX slot 15
//!    2080          2081                          2095
//! ```
//!
//! [`AUX_SLOTS`] is fifteen because that is how many AUX channels the runtime model can hold: a plan is
//! at most sixteen connections, one of which may be the Primary (`DesiredRuntime::normalize`). The
//! number is stated once here and the model's own ceiling is expressed in terms of it, so the pool and
//! the model cannot drift apart.
//!
//! # What is *not* in the block: the WARP sidecar
//!
//! A WARP node is an ordinary `servers` row whose peer is a loopback process this product owns — the
//! Xray sidecar, for both `WireGuard` and MASQUE since `ADR-0203`. That process's SOCKS port is an
//! **internal** address: nothing a user types ever names it, and the plan that dials it is recompiled
//! with whatever port the process actually bound. It is therefore chosen the way
//! [`crate::ports`]'s neighbour `neko-runtime::xray` chooses the xhttp sidecar's port — by the
//! operating system, on `127.0.0.1:0` (`ADR-0118`).
//!
//! This module used to reserve a sixteen-port WARP block above the AUX run and publish one port per
//! WARP row from it. That was wrong twice over: the port was a *storage* fact derived from a slot, so
//! one installation could hold only one sidecar at a time, and the block existed to make a single
//! number mean "the WARP tunnel" — a distinction the ordinary-group model does not have. The block is
//! gone; the base is the Primary, the run above it is the AUX channels, and nothing else.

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

/// The offset from the distribution base to the **third chain level**'s own base.
///
/// The chain has three roles, and each role publishes its own listeners: the Primary on `base`, a
/// second-level AUX channel on `base + slot`, and a third-level member on `base + 1000 + slot`. The
/// offset is stated once here, so moving the installation with [`BASE_PORT_ENV`] moves the third
/// level with it — a user who moves the base to `3055` gets `4056` for `shift+1`, not a run from a
/// previous installation's block.
///
/// A thousand is far enough above [`AUX_SLOTS`] that the two runs can never meet, and leaves the
/// numbers between them free for everything a base is expected to walk over.
pub const MEGA_PORT_OFFSET: u16 = 1000;

/// The third-level base for a fresh installation: `2080 + 1000`.
///
/// This is a constant only because [`DEFAULT_BASE_PORT`] is; the number a running installation uses
/// is [`mega_base`]'s answer, which follows the configured base.
pub const MEGA_BASE_PORT: u16 = DEFAULT_BASE_PORT + MEGA_PORT_OFFSET;

/// How many third-level channels the mega block holds.
///
/// The same number as [`AUX_SLOTS`], and the ceiling has the same justification: a plan can hold at
/// most one member per port, and the block is the only place a third-level listener may publish.
pub const MEGA_SLOTS: u16 = AUX_SLOTS;

/// The number of ports above [`mega_base`] the block covers — [`MEGA_SLOTS`] minus one.
pub const MEGA_SPAN: u16 = MEGA_SLOTS - 1;

/// The largest base port that still leaves room for **the whole block** — the Primary, the AUX run
/// and the third-level run.
///
/// A base above this would push a derived port past `u16::MAX`, and a block that wraps is worse than
/// a block that is refused: the ports would silently become low numbers another service owns. The
/// ceiling is therefore the base whose **last third-level port** is `u16::MAX`, which is stricter
/// than the AUX-only ceiling because the third-level run is the highest of the three.
pub const MAX_BASE_PORT: u16 = u16::MAX - MEGA_PORT_OFFSET - MEGA_SLOTS;

/// The base of the third-level block for an installation whose Primary and AUX block starts at
/// `base`.
///
/// It is the base plus [`MEGA_PORT_OFFSET`], not a fixed number: the third level is part of the same
/// distribution block, so moving the block with [`BASE_PORT_ENV`] moves this run too. The base
/// itself is **reserved and never bound** — the first channel is `1`, so the default installation
/// gets `3081` for `shift+1` and `3095` for slot fifteen.
///
/// The addition saturates as a second line of defence; [`parse_base_port`] refuses a base that would
/// make the run wrap, so a base that arrived some other way still cannot produce a port below it.
#[must_use]
pub const fn mega_base(base: u16) -> u16 {
    base.saturating_add(MEGA_PORT_OFFSET)
}

/// The first port of the mega block for `base` — the slot `shift+1` names while the third level is
/// being managed.
#[must_use]
pub const fn first_mega_port(base: u16) -> u16 {
    mega_base(base).saturating_add(1)
}

/// The last port of the mega block for `base`.
#[must_use]
pub const fn last_mega_port(base: u16) -> u16 {
    mega_base(base).saturating_add(MEGA_SLOTS)
}

/// The port third-level slot `slot` maps to, or `None` when there is no such slot.
///
/// Slot `0` is the reserved base and is not a channel; slots are `1..=MEGA_SLOTS`, one-based like
/// [`aux_port`] because that is how the hotkeys are numbered.
#[must_use]
pub const fn mega_port(base: u16, slot: u16) -> Option<u16> {
    if slot == 0 || slot > MEGA_SLOTS {
        return None;
    }
    Some(mega_base(base).saturating_add(slot))
}

/// The mega block for `base`, as a range.
///
/// The range starts at [`first_mega_port`], not at [`mega_base`]: the base is reserved, and a caller
/// that asks "may this port be a third-level listener" must not be told yes for it.
#[must_use]
pub fn mega_range(base: u16) -> std::ops::RangeInclusive<u16> {
    first_mega_port(base)..=last_mega_port(base)
}

/// Whether `port` is one of `base`'s third-level channel ports.
///
/// Written as a comparison rather than `mega_range(base).contains(&port)` so the predicate stays
/// `const`; the lint that would prefer the method is allowed once, with the same reason
/// [`is_chain_port`] gives.
#[must_use]
#[allow(clippy::manual_range_contains)]
pub const fn is_mega_port(base: u16, port: u16) -> bool {
    port >= first_mega_port(base) && port <= last_mega_port(base)
}

/// The TUN bridge's loopback port when the base leaves it free (`CD-22`, `ADR-0132`).
///
/// This was a literal in `neko-runtime`. At every base in `2193..=2208` the block
/// `base..=base + AUX_SLOTS` contains it, so the bridge and an AUX channel bound the same port
/// (`P0.2`). The number is kept as the answer for every other base, so an ordinary configuration
/// does not change.
pub const TUN_BRIDGE_DEFAULT_PORT: u16 = 2208;

/// The TUN bridge's loopback port for `base`.
///
/// [`TUN_BRIDGE_DEFAULT_PORT`] unless one of the two other runs contains it: the Primary-and-AUX
/// block `base..=base + AUX_SLOTS`, or a third-level channel ([`is_mega_port`]). Then the bridge takes
/// the first port above the run that holds it, which no port of that run can be.
///
/// The third-level case is exotic but real: `base = 1200` puts its channels on `2201…2215`, and the
/// bridge would otherwise bind `2208` beside a third-level listener.
///
/// The rule cannot wrap: the first case fires only for bases up to `2208`, and the second only for
/// `1193..=1207`, so the answer is at most `2224`.
#[must_use]
pub const fn tun_bridge_port(base: u16) -> u16 {
    let block_end = base.saturating_add(AUX_SLOTS);
    let bridge = if base <= TUN_BRIDGE_DEFAULT_PORT && TUN_BRIDGE_DEFAULT_PORT <= block_end {
        block_end.saturating_add(1)
    } else {
        TUN_BRIDGE_DEFAULT_PORT
    };
    if is_mega_port(base, bridge) {
        last_mega_port(base).saturating_add(1)
    } else {
        bridge
    }
}

/// The first port `chain-in` may be given (`CD-05`, chain handbook §4.6).
pub const CHAIN_PORT_FIRST: u16 = 20_000;

/// The last port `chain-in` may be given.
///
/// The window sits below every desktop platform's ephemeral range — `32768…60999` on Linux,
/// `49152…65535` on macOS and Windows — because a port the OS hands to an outgoing connection is a
/// port a bind probe can win and then lose. Handbook §6 records the limit: a machine with a
/// widened ephemeral range can still collide, and the answer there is the retry and `PortBusy`,
/// not reading the platform's setting.
///
/// That bound is asserted **at compile time**, so widening the window is a build failure rather
/// than a test somebody has to remember to run.
pub const CHAIN_PORT_LAST: u16 = 32_767;

const _: () = assert!(
    CHAIN_PORT_LAST < 32_768,
    "Linux starts its ephemeral range at 32768"
);
const _: () = assert!(
    CHAIN_PORT_LAST < 49_152,
    "macOS and Windows start theirs at 49152"
);

/// Whether `port` may be taken by `chain-in` for an installation whose block starts at `base`.
///
/// Three owners share this namespace and none may be handed out: the Primary-and-AUX block
/// `base..=base + AUX_SLOTS`, the mega block ([`mega_range`]), and the TUN bridge. The bridge is
/// always **below** [`CHAIN_PORT_FIRST`]
/// — [`tun_bridge_port`] answers `2208` or at most `2224` — so it cannot collide with this window,
/// and the property test below is what keeps that from becoming an assumption the day the default
/// moves.
///
/// The port is *chosen* by a bind probe in `neko-runtime`; this is only the predicate that says
/// which answers are admissible, so the range and the two exclusions live in one place (`R14`).
///
/// # Why the bounds are written out
///
/// `clippy::manual_range_contains` would rather see `(FIRST..=LAST).contains(&port)`, and that
/// method is not `const` (`E0658`). This predicate is a function of two compile-time constants and
/// is `const` on purpose, so dropping `const` to satisfy a lint is the trade the lint is asking
/// for — and it is the wrong one. Allowed here, once, with the reason.
#[must_use]
#[allow(clippy::manual_range_contains)]
pub const fn is_chain_port(base: u16, port: u16) -> bool {
    if port < CHAIN_PORT_FIRST || port > CHAIN_PORT_LAST {
        return false;
    }
    let in_aux_block = port >= base && port <= base.saturating_add(AUX_SLOTS);
    !in_aux_block && !is_mega_port(base, port)
}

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
            "{BASE_PORT_ENV}={port} leaves no room for the {AUX_SLOTS} AUX ports above it \
             (the largest usable base is {MAX_BASE_PORT})"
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

    /// The number the ceiling is derived from: the last **third-level** port of the largest usable
    /// base is `u16::MAX`. The third-level run is the highest of the three, so it is what bounds the
    /// base; the AUX run still fits below it.
    #[test]
    fn the_block_leaves_room_for_every_derived_port() {
        assert_eq!(last_mega_port(MAX_BASE_PORT), u16::MAX);
        assert_eq!(mega_port(MAX_BASE_PORT, MEGA_SLOTS), Some(u16::MAX));
        assert!(last_aux_port(MAX_BASE_PORT) < last_mega_port(MAX_BASE_PORT));
        assert!(parse_base_port(&(MAX_BASE_PORT + 1).to_string()).is_err());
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
        // The last usable base is the one whose **last third-level port** is `u16::MAX`, so nothing
        // above it can wrap a derived port to a low number some unrelated service owns.
        assert_eq!(last_mega_port(MAX_BASE_PORT), u16::MAX);
        assert!(last_aux_port(MAX_BASE_PORT) < u16::MAX);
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

#[cfg(test)]
mod tun_bridge_tests {
    use super::*;

    /// The ordinary base keeps the default bridge port, so an installation that never moved its
    /// block sees no change in its TUN configuration.
    #[test]
    fn an_ordinary_base_keeps_the_default_bridge_port() {
        assert_eq!(tun_bridge_port(DEFAULT_BASE_PORT), TUN_BRIDGE_DEFAULT_PORT);
        assert_eq!(tun_bridge_port(3055), 2208);
    }

    /// `P0.2`: every base whose block holds the default port moves the bridge to the first port
    /// above the block. The example is the one the defect report used: base 2200 has AUX slot 8 at
    /// 2208, and the bridge is now 2216.
    #[test]
    fn a_block_holding_the_default_port_moves_the_bridge_above_it() {
        for base in 2193..=2208 {
            assert_eq!(tun_bridge_port(base), base + 16, "base {base}");
        }
        assert_eq!(tun_bridge_port(2200), 2216);
    }

    /// The edges of the rule: a block that ends just below 2208 or starts just above it does not
    /// contain the default port, so it keeps it.
    #[test]
    fn the_rule_does_not_fire_just_outside_the_range() {
        assert_eq!(
            tun_bridge_port(2192),
            TUN_BRIDGE_DEFAULT_PORT,
            "block 2192..=2207"
        );
        assert_eq!(
            tun_bridge_port(2209),
            TUN_BRIDGE_DEFAULT_PORT,
            "block 2209..=2224"
        );
    }

    /// The property the fix exists for, checked for every base the product accepts: the bridge is
    /// never a port of its own block, so it can never be bound twice.
    #[test]
    fn the_bridge_is_never_inside_its_own_block_for_any_usable_base() {
        for base in 1..=MAX_BASE_PORT {
            let bridge = tun_bridge_port(base);
            assert!(
                !(base..=base + AUX_SLOTS).contains(&bridge),
                "base {base} gives bridge {bridge} inside its block"
            );
        }
    }

    /// The largest base has no room above its block, and must not wrap: it keeps the default.
    #[test]
    fn the_largest_usable_base_does_not_overflow() {
        assert_eq!(tun_bridge_port(MAX_BASE_PORT), TUN_BRIDGE_DEFAULT_PORT);
    }
}

#[cfg(test)]
mod chain_port_tests {
    use super::*;

    /// The window is closed at both ends and open inside it, for an installation whose block is
    /// nowhere near it.
    #[test]
    fn the_window_has_the_ends_it_says_it_has() {
        let base = DEFAULT_BASE_PORT;
        assert!(!is_chain_port(base, CHAIN_PORT_FIRST - 1));
        assert!(is_chain_port(base, CHAIN_PORT_FIRST));
        assert!(is_chain_port(base, CHAIN_PORT_LAST));
        assert!(!is_chain_port(base, CHAIN_PORT_LAST + 1));
    }

    /// A base inside the window takes its own block out of it, and nothing else. The example is the
    /// one the handbook's §4.6 sentence describes: a base of `20000` is admissible, and its block
    /// `20000..=20015` belongs to the Primary and its AUX channels.
    #[test]
    fn a_block_inside_the_window_is_excluded_from_it() {
        let base = CHAIN_PORT_FIRST;
        for port in base..=base + AUX_SLOTS {
            assert!(!is_chain_port(base, port), "port {port} is in the block");
        }
        // The port just above the block is in the window and outside the block, so it is the first
        // admissible answer — the retry the chooser is expected to take. A port below the window is
        // not admissible at all, which the ends test above covers.
        assert!(is_chain_port(base, base + AUX_SLOTS + 1));
    }

    /// The property the two owners of the namespace need: for **every** usable base, no port
    /// `chain-in` may take is a port the AUX block owns.
    ///
    /// The sweep is over the bases whose block can reach into the window, not over the whole space:
    /// every base times every port would be eight hundred million assertions, which is a benchmark,
    /// not a test. The last assertion in the loop is the control that keeps the rest from passing
    /// because the predicate is simply always false.
    #[test]
    fn no_admissible_chain_port_is_an_aux_port() {
        let first_relevant = CHAIN_PORT_FIRST.saturating_sub(AUX_SLOTS);
        for base in first_relevant..=CHAIN_PORT_LAST {
            for port in base..=base + AUX_SLOTS {
                if !(CHAIN_PORT_FIRST..=CHAIN_PORT_LAST).contains(&port) {
                    continue;
                }
                assert!(
                    !is_chain_port(base, port),
                    "base {base} would give chain-in the AUX port {port}"
                );
            }
            // The control: a port just above the AUX run is inside the window and outside both
            // runs of this base, so a `false` answer would mean the predicate stopped measuring.
            let control = base + AUX_SLOTS + 1;
            if base + AUX_SLOTS < CHAIN_PORT_LAST && !is_mega_port(base, control) {
                assert!(
                    is_chain_port(base, control),
                    "base {base} refuses a port no block of its own owns, so the predicate is not \
                     measuring the block"
                );
            }
        }
    }

    /// The TUN bridge is always below the window, which is why [`is_chain_port`] does not exclude it
    /// and why the day the bridge's default moves is the day this test fails instead of the day a
    /// bridge port is handed to `chain-in`.
    #[test]
    fn the_tun_bridge_is_always_below_the_chain_window() {
        for base in 1..=MAX_BASE_PORT {
            let bridge = tun_bridge_port(base);
            assert!(
                bridge < CHAIN_PORT_FIRST,
                "base {base} puts the TUN bridge at {bridge}, inside the chain window"
            );
        }
    }

    /// The mega block is a third owner of the same namespace, and `chain-in` must not be handed any
    /// of its ports either. The run is always below the window today, so the assertion is a
    /// regression guard for the day the fixed base moves up.
    #[test]
    fn no_admissible_chain_port_is_a_mega_port() {
        for base in 1..=MAX_BASE_PORT {
            for slot in 1..=MEGA_SLOTS {
                let port = mega_port(base, slot).expect("slot is in range");
                assert!(
                    !is_chain_port(base, port),
                    "base {base} would give chain-in the mega port {port}"
                );
            }
        }
    }
}

#[cfg(test)]
mod mega_port_tests {
    use super::*;

    /// The ordinary installation: the run follows the base by [`MEGA_PORT_OFFSET`], the first channel
    /// is `3081`, and the base itself is reserved rather than being a channel.
    #[test]
    fn the_mega_block_follows_the_base() {
        assert_eq!(mega_base(DEFAULT_BASE_PORT), MEGA_BASE_PORT);
        assert_eq!(MEGA_BASE_PORT, 3080);
        assert_eq!(first_mega_port(DEFAULT_BASE_PORT), 3081);
        assert_eq!(last_mega_port(DEFAULT_BASE_PORT), 3095);
        assert_eq!(mega_port(DEFAULT_BASE_PORT, 1), Some(3081));
        assert_eq!(mega_port(DEFAULT_BASE_PORT, MEGA_SLOTS), Some(3095));
        assert_eq!(
            mega_range(DEFAULT_BASE_PORT).count(),
            usize::from(MEGA_SLOTS)
        );
        assert!(
            !is_mega_port(DEFAULT_BASE_PORT, MEGA_BASE_PORT),
            "the base is reserved, not a channel"
        );
        assert!(is_mega_port(DEFAULT_BASE_PORT, 3081));
        assert!(!is_mega_port(DEFAULT_BASE_PORT, 3096));
    }

    /// The maintainer's rule restated as a test: a launcher that moves the base moves the third-level
    /// run with it. `3055` was already the module's example for the AUX block, so it is the example
    /// here too.
    #[test]
    fn moving_the_base_moves_the_mega_block() {
        assert_eq!(mega_base(3055), 4055);
        assert_eq!(first_mega_port(3055), 4056);
        assert_eq!(last_mega_port(3055), 4070);
        assert_eq!(mega_port(3055, 1), Some(4056));
        assert_eq!(mega_port(3055, MEGA_SLOTS), Some(4070));
    }

    #[test]
    fn mega_slot_numbers_are_one_based_and_bounded() {
        assert_eq!(mega_port(DEFAULT_BASE_PORT, 0), None);
        assert_eq!(mega_port(DEFAULT_BASE_PORT, MEGA_SLOTS + 1), None);
    }

    /// The property the two runs need for **every** base the product accepts: no third-level channel
    /// is a Primary, AUX or TUN-bridge port. The TUN case is not hypothetical — a base of `1200`
    /// puts the third-level run on `2201…2215`, which holds the default bridge port.
    #[test]
    fn the_mega_block_never_shares_a_port_with_another_owner() {
        for base in 1..=MAX_BASE_PORT {
            let aux_end = base.saturating_add(AUX_SLOTS);
            for slot in 1..=MEGA_SLOTS {
                let port = mega_port(base, slot).expect("slot is in range");
                assert!(
                    !(base..=aux_end).contains(&port),
                    "base {base}: mega port {port} is in the Primary/AUX block"
                );
                assert_ne!(
                    port,
                    tun_bridge_port(base),
                    "base {base}: mega port {port} is the TUN bridge"
                );
            }
        }
    }

    /// The bridge moves above the third-level run when that run holds it, and stays put otherwise.
    #[test]
    fn the_tun_bridge_steps_over_a_third_level_run_that_holds_it() {
        // `1200 + 1000 = 2200`, channels `2201…2215`: the default 2208 is inside.
        assert_eq!(tun_bridge_port(1200), 2216);
        // Just outside the run, the bridge keeps its ordinary port.
        assert_eq!(tun_bridge_port(1192), TUN_BRIDGE_DEFAULT_PORT);
        assert_eq!(tun_bridge_port(1208), TUN_BRIDGE_DEFAULT_PORT);
    }

    /// The third-level run can be inside the `chain-in` window for a base in `19000…31767`, and
    /// `chain-in` must never be handed one of its ports.
    #[test]
    fn the_third_level_run_is_excluded_from_the_chain_window() {
        let base = 19_500;
        assert!((CHAIN_PORT_FIRST..=CHAIN_PORT_LAST).contains(&first_mega_port(base)));
        for slot in 1..=MEGA_SLOTS {
            let port = mega_port(base, slot).expect("slot is in range");
            assert!(!is_chain_port(base, port), "port {port} was given away");
        }
    }

    /// The largest accepted base puts the last third-level port at `u16::MAX` and cannot wrap.
    #[test]
    fn the_largest_usable_base_does_not_wrap_the_mega_block() {
        assert_eq!(last_mega_port(MAX_BASE_PORT), u16::MAX);
        assert_eq!(mega_port(MAX_BASE_PORT, MEGA_SLOTS), Some(u16::MAX));
        assert!(parse_base_port(&(MAX_BASE_PORT + 1).to_string()).is_err());
    }

    /// A base that would have collided with the old fixed run is ordinary now: the third-level run
    /// simply follows the AUX block.
    #[test]
    fn a_base_near_the_default_mega_run_is_accepted() {
        assert_eq!(parse_base_port("3070"), Ok(3070));
        assert_eq!(mega_base(3070), 4070);
        assert_eq!(mega_port(3070, 2), Some(4072));
    }
}
