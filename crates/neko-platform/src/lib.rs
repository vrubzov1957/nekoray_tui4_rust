#![forbid(unsafe_code)]

pub mod clipboard;
pub mod config;
pub mod elevation;
pub mod identity;
pub mod owner_lock;
pub mod paths;
pub mod process;
pub mod service;
pub mod system_proxy;

pub use config::{AppConfig, EffectsMode, FileLogMode, UpdateChannel};
pub use identity::{ProcessIdentity, ProcessInstance};
pub use owner_lock::{OwnerLock, OwnerRecord};
pub use paths::AppPaths;
pub use system_proxy::{NativeSystemProxy, ProxySnapshot, SystemProxyBackend};
