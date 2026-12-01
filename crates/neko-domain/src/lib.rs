#![forbid(unsafe_code)]

pub mod awg;
pub mod build_meta;
pub mod chain;
pub mod dns;
pub mod dto;
pub mod error;
pub mod event;
pub mod group;
pub mod ids;
pub mod lan;
pub mod layer;
pub mod mieru;
pub mod operation;
pub mod ports;
pub mod profile;
// ProtonVPN's public vocabulary (catalog, plan limits, node name). Unconditional: a Proton node is
// an ordinary `Wg` row, so the panel and the diagnostic need these types wherever `wgconf` is built.
pub mod proton;
// Whether a start brings the previous runtime back (`NEKOTUI_RESTORE`). Unconditional: the policy
// is read by both binaries and by neither subsystem in particular.
pub mod restore_on_start;
pub mod runtime;
pub mod server;
pub mod sidecar;
pub mod warp;
pub mod warp_node;
// The `wg-quick`/AmneziaWG grammar. **Not** behind `warp`: an imported `.conf` is an ordinary
// server that the smart importer must understand whether or not the WARP acquisition surface is
// compiled in, and the node types it fills live in the unconditional `warp_node` module.
pub mod wgconf;
pub mod zapret;

pub use awg::*;
pub use build_meta::*;
pub use chain::*;
pub use dns::*;
pub use dto::*;
pub use error::*;
pub use event::*;
pub use group::*;
pub use ids::*;
pub use lan::*;
pub use layer::*;
pub use mieru::*;
pub use operation::*;
pub use ports::*;
pub use profile::*;
pub use proton::*;
pub use restore_on_start::*;
pub use runtime::*;
pub use server::*;
pub use sidecar::*;
pub use warp::*;
pub use warp_node::*;
pub use zapret::*;
