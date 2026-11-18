#![forbid(unsafe_code)]

pub mod clipboard;
pub mod config;
pub mod dns_host_port;
pub mod dns_probe;
pub mod elevation;
pub mod first_run;
pub mod fs_private;
pub mod identity;
pub mod logging;
pub mod net;
pub mod owner_lock;
pub mod paths;
pub mod process;
pub mod service;
pub mod system_dns;
pub mod system_proxy;
pub mod terminal;
pub mod transfer;
pub mod tun_bypass;
pub mod tun_helper_ipc;
// DEPRECATED (ADR-0044, removed from the tree's active path): the macOS `zapretd` launchd daemon.
// The raw tier's engine is a Linux container exit now, so nothing on a strategy's path needs the
// daemon's system paths, its job steps or its status. The module file is kept beside this as
// `zapret_daemon.rs.deprecated` until the whole track is green without it, then deleted.
// pub mod zapret_daemon;

pub use config::{AppConfig, EffectsMode, FileLogMode, MASQUE_SNI_ENV, UpdateChannel};
pub use first_run::{DEFAULTS_FILE_ENV, DEFAULTS_FILE_NAME, FirstRunDefaults};
pub use identity::{ProcessIdentity, ProcessInstance};
pub use logging::{LogComponent, LogPaths, LoggingGuards, init_logging};
pub use owner_lock::{OwnerLock, OwnerRecord, live_owner_excluding};
pub use paths::AppPaths;
pub use system_dns::{
    DnsOsSnapshot, MacDnsSnapshot, MacServiceDns, NativeSystemDns, ResolvedDnsSnapshot,
    ResolvedLinkDns, SystemDnsBackend,
};
pub use system_proxy::{NativeSystemProxy, ProxySnapshot, SystemProxyBackend};
pub use tun_helper_ipc::{Message as TunHelperMessage, token_path_for};
// pub use zapret_daemon::{DaemonStatus, ZapretSystemPaths};
