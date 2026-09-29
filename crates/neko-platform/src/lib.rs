#![forbid(unsafe_code)]

pub mod clipboard;
pub mod config;
pub mod elevation;
pub mod identity;
pub mod logging;
pub mod net;
pub mod owner_lock;
pub mod paths;
pub mod process;
pub mod service;
pub mod system_proxy;
pub mod transfer;
pub mod tun_bypass;
// DEPRECATED (ADR-0044, removed from the tree's active path): the macOS `zapretd` launchd daemon.
// The raw tier's engine is a Linux container exit now, so nothing on a strategy's path needs the
// daemon's system paths, its job steps or its status. The module file is kept beside this as
// `zapret_daemon.rs.deprecated` until the whole track is green without it, then deleted.
// pub mod zapret_daemon;

pub use config::{AppConfig, EffectsMode, FileLogMode, UpdateChannel};
pub use identity::{ProcessIdentity, ProcessInstance};
pub use logging::{LogComponent, LogPaths, LoggingGuards, init_logging};
pub use owner_lock::{OwnerLock, OwnerRecord};
pub use paths::AppPaths;
pub use system_proxy::{NativeSystemProxy, ProxySnapshot, SystemProxyBackend};
// pub use zapret_daemon::{DaemonStatus, ZapretSystemPaths};
