use neko_domain::{ErrorCode, PublicError};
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
