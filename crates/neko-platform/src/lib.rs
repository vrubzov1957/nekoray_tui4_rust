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
pub mod zapret_daemon;

pub use config::{AppConfig, EffectsMode, FileLogMode, UpdateChannel};
pub use identity::{ProcessIdentity, ProcessInstance};
pub use logging::{LogComponent, LogPaths, LoggingGuards, init_logging};
pub use owner_lock::{OwnerLock, OwnerRecord};
pub use paths::AppPaths;
pub use system_proxy::{NativeSystemProxy, ProxySnapshot, SystemProxyBackend};
pub use zapret_daemon::{DaemonStatus, ZapretSystemPaths};
