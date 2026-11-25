//! The modal body arms, one module per family (iteration 100, analysis stage 2d).
//!
//! `modal::render` measures the window, draws the frame and dispatches here. Each module owns the
//! arms for its own `ModalState` variants, so the largest function in the crate is a geometry table
//! plus a match over families rather than a thousand-line match over every variant.

pub(super) mod confirm;
pub(super) mod connections;
pub(super) mod groups;
pub(super) mod help;
pub(super) mod import;
pub(super) mod layer;
pub(super) mod profiles;
pub(super) mod servers;
pub(super) mod warp;
pub(super) mod zapret;
