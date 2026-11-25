//! Which program carries a node's tunnel, and the vocabulary a sidecar is named by.
//!
//! # Why this is its own module
//!
//! Iteration 78 gave the product a **second** sidecar binary: `sing-box-lx`, which is the only
//! engine that speaks `AmneziaWG` (`ADR-0209`). A third kind of node — an AUX that needs Xray but is
//! not a WARP transport — made the same trip at the same time (`ADR-0210`). The engine is therefore
//! no longer a WARP detail: `xray` runs WARP and Xray-required nodes, `sing-box-lx` runs `AmneziaWG`,
//! and both are described by one type here.
//!
//! # What is *not* here
//!
//! Resolution (config path → environment → bundled `bin/`) is I/O and lives in
//! `neko_runtime::sidecar::resolver`. Rendering is per-engine and lives beside each renderer. This
//! module is the name, its stored spelling and its binary name — the three facts a caller outside the
//! runtime needs, and the ones that must not drift between the badge, the stored column and the
//! spawn.
//!
//! # Adding another engine
//!
//! One variant here, one renderer, one resolver entry. The pipeline — actor, per-node ports,
//! digests, chain hop, sweep — is written against this type and does not change, which is the whole
//! reason the type exists (`ADR-0209` §"Engine seam").

use serde::{Deserialize, Serialize};

/// Which program carries a node's tunnel.
///
/// The stored spellings are stable: `"xray"` is what a `warp_profiles` row and every snapshot already
/// say, and `"sing_box_lx"` is what `servers.runtime_backend` says for an `AmneziaWG` node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidecarEngineKind {
    /// The `xray` sidecar: `WireGuard` outbound plus `streamSettings.finalmask.udp[noise]`, the
    /// `masque` outbound since `ADR-0203`, and any ordinary outbound rendered for an AUX that stock
    /// sing-box cannot express (`ADR-0210`).
    Xray,
    /// The `sing-box-lx` build (`ADR-0209`): stock sing-box plus downstream features this product
    /// needs where stock sing-box and Xray both cannot go — `AmneziaWG` today.
    ///
    /// Not to be confused with [`neko_domain::RequiredBackend::SingBox`], which is the *stock*
    /// binary that runs the plan itself.
    SingBoxLx,
    /// The `mieru` client (`ADR-0251`): a loopback SOCKS5 process speaking `mieru`'s own protocol.
    ///
    /// A fourth engine rather than a protocol implementation. The upstream binary owns the wire
    /// format, the traffic patterns and the cipher; this product owns the lifecycle, the port and
    /// the plan bridge, exactly as it does for every other sidecar.
    Mieru,
}

impl SidecarEngineKind {
    /// The stable string this engine is stored, logged and rendered as.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Xray => "xray",
            Self::SingBoxLx => "sing-box-lx",
            Self::Mieru => "mieru",
        }
    }

    /// The file name the release bundle gives this engine's binary.
    ///
    /// The two are different spellings on purpose: the short one is stored and read by a human, the
    /// long one is a file name the packaging scripts and the resolver share.
    #[must_use]
    pub const fn binary_name(self) -> &'static str {
        match self {
            Self::Xray => "xray",
            Self::SingBoxLx => "sing-box-lx",
            Self::Mieru => "mieru",
        }
    }

    /// Every engine this build can actually run.
    ///
    /// Kept as a slice so a future engine is added in one place and every iteration over the engines
    /// picks it up.
    pub const ALL: &'static [Self] = &[Self::Xray, Self::SingBoxLx, Self::Mieru];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_engine_spellings_are_the_stored_ones() {
        assert_eq!(SidecarEngineKind::Xray.as_str(), "xray");
        assert_eq!(SidecarEngineKind::SingBoxLx.as_str(), "sing-box-lx");
        assert_eq!(SidecarEngineKind::SingBoxLx.binary_name(), "sing-box-lx");
        assert_eq!(
            SidecarEngineKind::ALL,
            [
                SidecarEngineKind::Xray,
                SidecarEngineKind::SingBoxLx,
                SidecarEngineKind::Mieru
            ]
        );
        // The serde spelling is the same one the column uses.
        assert_eq!(
            serde_json::to_string(&SidecarEngineKind::SingBoxLx).unwrap(),
            "\"sing_box_lx\""
        );
    }
}
