//! Raw-tier engine backends.
//!
//! One engine per platform (ADR-0027 decision 2), so each module is gated to the platform whose
//! engine it supervises. The shared contract lives in [`crate::zapret::supervisor`], not here.

#[cfg(target_os = "linux")]
pub mod nfqws;
