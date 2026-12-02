#![forbid(unsafe_code)]

pub mod app;
/// The daemon's own observation of the live state, and the start that brings it back (iteration 63).
/// A private module for the same reason `layer` is: what it exposes is a method on `AppService`.
mod auto_layer;
mod backup;
pub mod catalog;
// Chain mode's control-side pre-flight (handbook §5.1). Behind no feature: the policy table it reads
// is unconditional, and the connect paths it guards exist in every build.
pub mod chain;
// The Primary/AUX disconnect operations moved out of `app.rs` (iteration 100, analysis stage 2a).
mod connect;
pub mod diagnostics;
pub mod dns;
pub mod event_hub;
pub mod groups;
pub mod import_registry;
// The snapshot layer's control side (snapshot handbook §7, §8, §9). A private module: everything it
// exposes is either a method on `AppService` (which is what the API and the TUI call) or a
// `pub(crate)` internal path the transaction shares with `app.rs`. Nothing of it is part of this
// crate's public surface, which is what `B-2` asks for.
mod layer;
mod legacy_backup;
pub mod operation_registry;
pub mod proton;
pub mod subscription_service;
// The process-wide budget for concurrent measurements (iteration 106). Private: it is a field of
// `AppService`'s `Inner`, not a second public service.
mod test_scheduler;

pub use app::{AppService, AppServiceConfig};
pub use dns::{DnsDoctor, DnsGuardAction, DnsGuardOutcome, DnsProbeReport, DnsService, DnsSetup};
pub use event_hub::EventSubscription;
pub use proton::{
    CATALOG_TTL_MS, ProtonAcquire, ProtonAcquired, ProtonNodeAdded, ProtonStatus, via_url,
};
// `user_groups` by name, because the TUI's funnel reaches for it as `neko_control::user_groups` —
// the same call `AppService::groups` makes, which is the point. `complete_group_reorder` is *not*
// re-exported: it is how a reorder of the visible list reaches the store, which is `AppService`'s
// business and nobody else's.
pub use groups::user_groups;
// The WARP subsystem's control layer (handbook §5W-3). `WarpService` is re-exported with the rest
// because it is one of the four subsystems the interface drives; `TunnelEngine` and `PrimarySwitch`
// are not re-exported, because they exist for `AppService`'s `impl` and for tests, and a caller that
// needs them is a caller that has bypassed the service.
//
// Unconditional since `ADR-0254`: WARP is a product feature and the off-build was never exercised.
pub use warp::{
    WarpAcquire, WarpEngineHandle, WarpProfileAdded, WarpSetup, WarpStatus, secrets_from_spec,
};

// The runtime facts the interface has to be able to state for itself. A TUN that captures the
// container's traffic makes an exit a tunnel path rather than a strategy path, and the surface that
// reports exits is the `m` window — so it needs both the answer (`is_in_force`) and, when the answer
// is no, which mechanism this platform has, without depending on `neko-runtime` itself.
pub use neko_runtime::singbox::{BypassMechanism, is_in_force, mechanism};

pub mod runtime_recovery;
pub mod warp;
pub mod zapret;

pub use zapret::{
    EMBEDDED_PACK, SeedFilter, ZapretArmOutcome, ZapretBatchFailure, ZapretBatchOutcome,
    ZapretCaptureReport, ZapretCatalog, ZapretEnableOutcome, ZapretEnablePlacement, ZapretExit,
    ZapretExitConfig, ZapretExitExport, ZapretExitRow, ZapretExitStatus, ZapretExitTarget,
    ZapretGroup, ZapretImportDefaults, ZapretImportOutcome, ZapretImportRequest,
    ZapretPackInstallReport, ZapretPackPreview, ZapretService, ZapretSkip,
    container_router_guidance, container_tier_hint, exit_slot_port, exit_target,
};

// A strategy's engine is half of its identity (`ADR-0086`), and it is reachable from here because a
// caller reads it off [`ZapretExitRow::engine`] and hands it back in [`ZapretExitTarget::Strategy`].
// Re-exported rather than left to `neko-domain` so that a UI keeps the layering rule the workspace
// states — `neko-tui` reaches the domain through `neko-control`/`neko-api` and not directly.
pub use neko_domain::EngineFamily;
