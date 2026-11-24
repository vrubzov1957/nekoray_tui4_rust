use neko_domain::{CHAIN_PORT_FIRST, CHAIN_PORT_LAST, ErrorCode, PublicError, is_chain_port};
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};

pub fn allocate(preferred: u16, span: u16) -> Result<u16, PublicError> {
    allocate_reserved(preferred, span, &[])
}

/// [`allocate`], over a range that also excludes `reserved`.
///
/// The reserved set is what makes the AUX pool one pool rather than two: a zapret exit publishes from
/// the same 208x range the runtime's own SOCKS listeners use, so the search has to skip the ports the
/// runtime holds *or has planned* — a port it has assigned but sing-box has not bound yet fails the
/// [`is_free`] probe and would otherwise be handed out twice (see `neko_domain::ports`).
///
/// The search is nearest-first, walking upward from `preferred`, and a port is skipped when it is
/// reserved, when nothing can bind it, or when adding the offset would wrap.
///
/// # Errors
///
/// [`ErrorCode::PortBusy`] when every port in the range is taken.
pub fn allocate_reserved(preferred: u16, span: u16, reserved: &[u16]) -> Result<u16, PublicError> {
    for delta in 0..=span {
        if let Some(port) = preferred.checked_add(delta)
            && !reserved.contains(&port)
            && is_free(port)
        {
            return Ok(port);
        }
    }
    Err(PublicError::new(
        ErrorCode::PortBusy,
        format!("no free port in range starting at {preferred}"),
    ))
}

/// Choose the **private** loopback entry of every channel the active router can name (`ADR-0247`).
///
/// The number is not part of the model — the model names the public `208n` — and it is not a public
/// listener: it is the address a shuffle rule's `to-<port>` outbound dials so the flow does not
/// re-enter a listener that applies the table. Like [`crate::chain::choose_mega_in_ports`], it lives
/// in the `chain-in` window (admissible means [`is_chain_port`], so it can never be a public port),
/// and `existing` is the previous apply's answer, reused for the same reason: a different number
/// changes the channel's config and restarts it for no visible reason.
///
/// `reserved` is every port this plan already owns (`chain-in`, each `mega-in`, the public channels,
/// the TUN bridge). `owned` is the set the current runtime already binds, which is reusable even
/// though a bind probe would call it busy — the slot is about to be replaced.
///
/// # Errors
///
/// [`ErrorCode::PortBusy`] when the window has no admissible, unplanned and free port left.
pub fn choose_shuffle_in_ports(
    base: u16,
    reserved: &[u16],
    wanted: &[u16],
    existing: &[(u16, u16)],
    owned: &[u16],
) -> Result<HashMap<u16, u16>, PublicError> {
    let owned: HashSet<u16> = owned.iter().copied().collect();
    let mut chosen: HashMap<u16, u16> = HashMap::with_capacity(wanted.len());
    let mut taken: HashSet<u16> = HashSet::with_capacity(wanted.len());
    for public in wanted {
        let Some((_, port)) = existing.iter().find(|(known, _)| known == public) else {
            continue;
        };
        if taken.contains(port) || reserved.contains(port) {
            continue;
        }
        chosen.insert(*public, *port);
        taken.insert(*port);
    }
    for public in wanted {
        if chosen.contains_key(public) {
            continue;
        }
        let mut found = None;
        for port in CHAIN_PORT_FIRST..=CHAIN_PORT_LAST {
            if !is_chain_port(base, port) || reserved.contains(&port) || taken.contains(&port) {
                continue;
            }
            if !owned.contains(&port) && !is_free(port) {
                continue;
            }
            found = Some(port);
            break;
        }
        let port = found.ok_or_else(|| {
            PublicError::new(
                ErrorCode::PortBusy,
                format!("no free shuffle-in port in {CHAIN_PORT_FIRST}..={CHAIN_PORT_LAST}"),
            )
        })?;
        chosen.insert(*public, port);
        taken.insert(port);
    }
    Ok(chosen)
}

/// [`allocate_reserved`] searched **downward**, from `preferred` to `preferred - span`.
///
/// The direction is the whole point: the AUX pool has two writers, and they meet at the ends rather
/// than in the middle. A channel (`+`) takes the lowest free slot, while a strategy test's probe
/// takes the highest one (ADR-0160), so a test and a channel do not compete for 2081 until the pool
/// is nearly full. The search is otherwise identical: reserved and unbindable ports are skipped, and
/// a range with no free port is `PortBusy`.
///
/// # Errors
///
/// [`ErrorCode::PortBusy`] when every port in the range is taken.
pub fn allocate_reserved_down(
    preferred: u16,
    span: u16,
    reserved: &[u16],
) -> Result<u16, PublicError> {
    for delta in 0..=span {
        if let Some(port) = preferred.checked_sub(delta)
            && !reserved.contains(&port)
            && is_free(port)
        {
            return Ok(port);
        }
    }
    Err(PublicError::new(
        ErrorCode::PortBusy,
        format!("no free port in range ending at {preferred}"),
    ))
}

pub fn require_free(port: u16) -> Result<(), PublicError> {
    if is_free(port) {
        Ok(())
    } else {
        Err(PublicError::new(
            ErrorCode::PortBusy,
            format!("port {port} is busy"),
        ))
    }
}
#[must_use]
pub fn is_free(port: u16) -> bool {
    TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// A reserved port is never handed out, even when it is free — which is the whole reason the
    /// set exists: the runtime can have *planned* a 208x port that nothing has bound yet.
    #[test]
    fn a_reserved_port_is_skipped_even_while_it_is_free() {
        // Pick a range we can be confident is free, then reserve its first port.
        let base = 45_000u16;
        assert!(is_free(base), "the test range must start free");
        let allocated =
            allocate_reserved(base, 3, &[base]).expect("a free port above the reserved one");
        assert_eq!(allocated, base + 1);
        // Without the reservation the first port is the answer, so the set is what moved it.
        assert_eq!(allocate(base, 3).expect("the first port"), base);
    }

    /// A port something is bound to is skipped, which is how a running container's published port is
    /// protected from the runtime and vice versa.
    #[test]
    fn a_bound_port_is_skipped() {
        let bound = TcpListener::bind("127.0.0.1:0").expect("an ephemeral listener");
        let port = bound.local_addr().expect("an address").port();
        assert!(!is_free(port));
        let allocated = allocate_reserved(port, 1, &[]).expect("a free neighbour");
        assert_ne!(allocated, port);
        assert_eq!(allocated, port + 1);
    }

    /// A shuffle-in port is remembered, because a different number would restart the channel for a
    /// reason the user cannot see.
    #[test]
    fn the_shuffle_in_allocator_reuses_its_previous_answer() {
        let wanted = [2080u16, 2081, 2083];
        let first =
            choose_shuffle_in_ports(2080, &[], &wanted, &[], &[]).expect("the window has room");
        assert_eq!(first.len(), wanted.len());
        assert_ne!(first[&2080], first[&2081]);
        let remembered = first.iter().map(|(k, v)| (*k, *v)).collect::<Vec<_>>();
        let again = choose_shuffle_in_ports(2080, &[], &wanted, &remembered, &[])
            .expect("the remembered answer is still usable");
        assert_eq!(again, first);
    }

    /// The window is shared with `chain-in` and `mega-in`, so a port this plan already owns is never
    /// handed out twice.
    #[test]
    fn a_reserved_shuffle_in_port_is_skipped() {
        let first =
            choose_shuffle_in_ports(2080, &[], &[2080], &[], &[]).expect("the first answer")[&2080];
        let second = choose_shuffle_in_ports(2080, &[first], &[2080], &[], &[])
            .expect("a port above the reserved one")[&2080];
        assert_ne!(second, first);
        assert!(is_chain_port(2080, second));
    }

    /// A window with nothing left is `PortBusy`, not a silent reuse of a reserved port.
    #[test]
    fn the_shuffle_in_allocator_reports_a_full_window() {
        let all: Vec<u16> = (CHAIN_PORT_FIRST..=CHAIN_PORT_LAST)
            .filter(|port| is_chain_port(2080, *port))
            .collect();
        assert_eq!(
            choose_shuffle_in_ports(2080, &all, &[2080], &[], &[])
                .expect_err("no free port")
                .code,
            ErrorCode::PortBusy
        );
    }

    /// The downward search is the probe's half of the pool: the highest free port, not the lowest.
    ///
    /// This is what keeps a strategy test off the channel allocator's first choice. The reservation
    /// case is the one that matters — a probe already on the top slot must send the next probe one
    /// below it rather than replacing the running measurement.
    #[test]
    fn the_downward_search_takes_the_highest_free_port() {
        let last = 45_010u16;
        assert!(is_free(last), "the test range must start free");
        assert_eq!(
            allocate_reserved_down(last, 3, &[]).expect("the highest port"),
            last
        );
        assert_eq!(
            allocate_reserved_down(last, 3, &[last]).expect("the next port down"),
            last - 1
        );
        let all: Vec<u16> = (last - 3..=last).collect();
        assert_eq!(
            allocate_reserved_down(last, 3, &all)
                .expect_err("no free port in a fully reserved range")
                .code,
            ErrorCode::PortBusy
        );
    }
}
