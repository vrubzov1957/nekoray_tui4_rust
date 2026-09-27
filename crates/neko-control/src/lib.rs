#![forbid(unsafe_code)]

pub mod app;
mod backup;
pub mod catalog;
pub mod diagnostics;
pub mod event_hub;
pub mod import_registry;
mod legacy_backup;
pub mod operation_registry;
pub mod subscription_service;

pub use app::{AppService, AppServiceConfig};
pub use event_hub::EventSubscription;

pub mod runtime_recovery;
pub mod zapret;

pub use zapret::{
    ZapretBatchFailure, ZapretBatchOutcome, ZapretCaptureReport, ZapretCatalog,
    ZapretEnableOutcome, ZapretGroup, ZapretImportDefaults, ZapretImportOutcome,
    ZapretImportRequest, ZapretService,
};
