use neko_domain::{ErrorCode, PublicError};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};

pub fn allocate(preferred: u16, span: u16) -> Result<u16, PublicError> {
    for delta in 0..=span {
        if let Some(port) = preferred.checked_add(delta) {
            if is_free(port) {
                return Ok(port);
            }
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
pub fn is_free(port: u16) -> bool {
    TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)).is_ok()
}
