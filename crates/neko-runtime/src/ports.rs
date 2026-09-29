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
/// [`is_free`] probe and would otherwise be handed out twice (see `zapret::exit::HOST_PORT_BASE`).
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
}
