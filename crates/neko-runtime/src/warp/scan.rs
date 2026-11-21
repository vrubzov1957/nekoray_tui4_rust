//! Which endpoints an acquire panel measures, in which order, and how many at a time.
//!
//! # The shape the research asks for
//!
//! `warpscout` shuffles the 256 addresses **inside each /24** and walks the /24s in a fixed order
//! (`pools.go::expandV4`). That is a cheap sample, not an unpattern. The laboratory measurement
//! (`warp-device-endpoint-colo-research-2026-11-21.md` §2.5) recommends the stronger shape: one
//! deterministic shuffle of the **whole** `(prefix, octet)` space per scan, a small budget per
//! round, jitter between starts and no more than two tunnels alive.
//!
//! This module owns exactly that: the space, the shuffle and a cursor. It starts nothing — the
//! control layer turns each [`WarpCandidate`] into a real sidecar through the product's own
//! `up_spec` — which is what makes the order and the budget testable without a process.
//!
//! # Why a cursor and not a fresh shuffle for "next"
//!
//! A user who asks for the next batch must not see addresses the previous batch already measured.
//! A cursor over one shuffled order guarantees that by construction; reshuffling and remembering
//! what was seen would be a second data structure with the same job.
//!
//! # What this is not
//!
//! It is not invisibility. Cloudflare sees the handshakes and the provider sees the UDP flows. The
//! budget limits the number of flows an ordinary user action creates; it does not hide them
//! (`ADR-0217`).

use super::wgconf::{ENDPOINT_PREFIXES, OWN_ENDPOINT_PORT, REGISTERED_ENDPOINT_PORTS};
use rand::SeedableRng as _;
use rand::seq::SliceRandom as _;

/// How many candidates one round measures unless the caller asks for less.
pub const DEFAULT_BATCH: usize = 20;

/// The hard ceiling on one round. A larger number is clamped rather than refused: the ceiling is a
/// politeness rule, and a UI that asked for 200 has a bug, not a reason to fail the action.
pub const MAX_BATCH: usize = 40;

/// One endpoint to measure: an address from the pool and the port to dial.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarpCandidate {
    pub address: String,
    pub port: u16,
}

impl WarpCandidate {
    /// `address:port`, the string the `warp_endpoints` row and the node's tunnel use.
    #[must_use]
    pub fn label(&self) -> String {
        format!("{}:{}", self.address, self.port)
    }
}

/// The whole pool in a shuffled order, with the cursor a scan resumes from.
#[derive(Debug, Clone)]
pub struct ScanSpace {
    candidates: Vec<WarpCandidate>,
    cursor: usize,
    seed: u64,
}

impl ScanSpace {
    /// Build the space for a device.
    ///
    /// `registered_ports` is the device's own registration answer. When it names [`OWN_ENDPOINT_PORT`]
    /// that port is used for every address, because it is the port every measured WireGuard tunnel
    /// in this corpus used; otherwise the first registered port is. The generator's `50`-port pool is
    /// **not** swept per address: the research measured the address as the variable that changes
    /// colo and the port as a second dimension only when the network closes 2408.
    #[must_use]
    pub fn for_device(registered_ports: &[u16], seed: u64) -> Self {
        let port = if registered_ports.contains(&OWN_ENDPOINT_PORT) {
            OWN_ENDPOINT_PORT
        } else {
            registered_ports
                .first()
                .copied()
                .unwrap_or(REGISTERED_ENDPOINT_PORTS[0])
        };
        let mut candidates = Vec::with_capacity(ENDPOINT_PREFIXES.len() * 254);
        for prefix in ENDPOINT_PREFIXES {
            for octet in 1..=254u16 {
                candidates.push(WarpCandidate {
                    address: format!("{prefix}.{octet}"),
                    port,
                });
            }
        }
        let mut rng = rand::rngs::StdRng::seed_from_u64(seed);
        candidates.shuffle(&mut rng);
        Self {
            candidates,
            cursor: 0,
            seed,
        }
    }

    /// The seed the order was built from. Exposed so a UI can show or persist it and re-create the
    /// same order with "next"/"rescan" semantics made explicit.
    #[must_use]
    pub const fn seed(&self) -> u64 {
        self.seed
    }

    /// The next batch, clamped to [`MAX_BATCH`], and the advanced cursor.
    ///
    /// The returned cursor is what a caller passes to the next call. A batch that reaches the end
    /// returns a short list; the caller decides whether that means "scan again", which is not this
    /// module's question.
    #[must_use]
    pub fn next_batch(&mut self, budget: usize) -> Vec<WarpCandidate> {
        let budget = budget.clamp(1, MAX_BATCH);
        let end = (self.cursor + budget).min(self.candidates.len());
        let batch = self.candidates[self.cursor..end].to_vec();
        self.cursor = end;
        batch
    }

    /// How many candidates have been handed out.
    #[must_use]
    pub const fn cursor(&self) -> usize {
        self.cursor
    }

    /// The remaining space, for a progress hint.
    #[must_use]
    pub fn remaining(&self) -> usize {
        self.candidates.len().saturating_sub(self.cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_space_covers_every_prefix_and_octet_once() {
        let space = ScanSpace::for_device(REGISTERED_ENDPOINT_PORTS, 7);
        assert_eq!(space.remaining(), ENDPOINT_PREFIXES.len() * 254);
        let mut seen = std::collections::HashSet::new();
        let mut space = space;
        loop {
            let batch = space.next_batch(MAX_BATCH);
            if batch.is_empty() {
                break;
            }
            for candidate in batch {
                assert!(
                    seen.insert(candidate.label()),
                    "{} twice",
                    candidate.label()
                );
            }
        }
        assert_eq!(seen.len(), ENDPOINT_PREFIXES.len() * 254);
    }

    #[test]
    fn one_seed_is_one_order_and_a_different_seed_is_another() {
        let first = ScanSpace::for_device(REGISTERED_ENDPOINT_PORTS, 1).next_batch(10);
        let same = ScanSpace::for_device(REGISTERED_ENDPOINT_PORTS, 1).next_batch(10);
        let other = ScanSpace::for_device(REGISTERED_ENDPOINT_PORTS, 2).next_batch(10);
        assert_eq!(first, same);
        assert_ne!(first, other);
    }

    #[test]
    fn a_batch_is_clamped_and_the_cursor_advances_by_what_was_returned() {
        let mut space = ScanSpace::for_device(REGISTERED_ENDPOINT_PORTS, 3);
        let batch = space.next_batch(10_000);
        assert_eq!(batch.len(), MAX_BATCH);
        assert_eq!(space.cursor(), MAX_BATCH);
        let second = space.next_batch(5);
        assert_eq!(second.len(), 5);
        assert_eq!(space.cursor(), MAX_BATCH + 5);
        assert!(second.iter().all(|candidate| !batch.contains(candidate)));
    }

    #[test]
    fn the_registered_port_is_preferred_and_the_pool_is_not_swept() {
        let mut space = ScanSpace::for_device(&[2408, 500, 1701, 4500], 9);
        for candidate in space.next_batch(MAX_BATCH) {
            assert_eq!(candidate.port, 2408);
        }
        let mut space = ScanSpace::for_device(&[500, 1701], 9);
        for candidate in space.next_batch(MAX_BATCH) {
            assert_eq!(candidate.port, 500);
        }
    }
}
