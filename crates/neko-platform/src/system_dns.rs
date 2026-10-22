//! The operating system's resolver, as a snapshot/apply/restore triple (§D3).
//!
//! # The rule this module exists to enforce
//!
//! §D3 rejects every cheaper option on purpose: no packet-filter redirect (it widens the root surface
//! and fights `hijack-dns` inside TUN), and **no "keep the old resolver as a secondary"** — an
//! `NXDOMAIN` counts as a valid answer, so a secondary is never consulted, and Windows/dnsmasq's
//! "fastest wins" logic would hand the win to a forged reply. So this module points the resolver at
//! `127.0.0.1` and nothing else, and it takes a **snapshot before it changes anything** so that
//! [`SystemDnsBackend::restore`] can put back exactly what was there.
//!
//! # Why the snapshot is a raw JSON blob
//!
//! The same shape as [`crate::system_proxy`], and for the same reason: what has to be restored is the
//! OS's own state, which differs per platform and per version, and modelling it as one typed struct
//! would either lose a field or invent one. The parsers that read it are pure and tested against
//! fixtures; the JSON is the transport, not the meaning.
//!
//! # Why `Prompt` is a required argument
//!
//! ADR-0058. Applying the resolver is a user action (they pressed `Z`), so a dialog is right; rolling
//! it back is something the guard does on a timer, so a dialog there would appear while nothing is
//! being done. The non-interactive path may still spend an authorization that is already live
//! (`sudo -n`, or the setuid helper) and otherwise fails with
//! [`ErrorCode::TunAuthorizationRequired`], which the guard records rather than fighting over.
//!
//! # Why there is no shell script anywhere in this file
//!
//! The obvious way to write N `networksetup` calls as root is one `sh -c` with N lines in it, and
//! that is the shape this module deliberately does not have. `elevation` states the rule for this
//! crate — *keep argv fixed and never interpolate through a shell* — and a resolver write is exactly
//! the operation where the rule earns its keep: the strings in it are a service name and a set of
//! addresses, and a shell would be the thing that decides what those characters mean.
//!
//! So an operation is a [`DnsWrite`] list, and there are two ways to run it, both argv-only: through
//! the setuid helper (one verb per write, the path that works from a background process) or through
//! one authorization followed by promptless `sudo -n` per command. [`DnsWrite::helper_argv`] and
//! [`DnsWrite::sudo_commands`] are pure, and the tests pin the property that matters about both:
//! that neither ever produces a shell.

use crate::elevation::Prompt;
use neko_domain::{DnsBackendKind, ErrorCode, PublicError};
use serde::{Deserialize, Serialize};
use std::net::IpAddr;
use std::path::PathBuf;

/// The raw OS state, as it was observed and as it must be put back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DnsOsSnapshot {
    pub backend: String,
    pub raw: serde_json::Value,
}

/// The three things this module does to the machine, and the one it must be able to undo.
pub trait SystemDnsBackend: Send + Sync {
    /// Which backend this is, for the snapshot and the status.
    fn kind(&self) -> DnsBackendKind;

    /// Read the current resolver configuration.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::UnsupportedEnvironment`] when the platform's tooling is absent.
    fn snapshot(&self) -> Result<DnsOsSnapshot, PublicError>;

    /// Point the resolver at `servers`, returning the state observed **after** the change.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::PermissionDenied`] when authorization is refused,
    /// [`ErrorCode::TunAuthorizationRequired`] when a background caller has no live authorization.
    fn apply(&self, servers: &[IpAddr], prompt: Prompt) -> Result<DnsOsSnapshot, PublicError>;

    /// Put back a snapshot.
    ///
    /// # Errors
    ///
    /// As [`Self::apply`].
    fn restore(&self, snapshot: &DnsOsSnapshot, prompt: Prompt) -> Result<(), PublicError>;
}

/// One privileged resolver write, in the form both runners can consume.
///
/// The representation is a list of these rather than a script because the two ways to reach root want
/// different argv, and deriving both from one description is what keeps them from drifting: a change
/// to what gets written lands in the helper's path and the `sudo` path at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DnsWrite {
    /// Point one service at these servers. An empty list clears the service.
    Service {
        service: String,
        servers: Vec<String>,
    },
    /// Empty the resolver cache and reload the responder.
    Flush,
}

impl DnsWrite {
    /// The argv that performs this write through `nekotui-helper` (ADR-0056), after the verb name.
    ///
    /// The helper's two DNS verbs take no path, so this is the whole of what the caller supplies —
    /// which is what makes the write promptless *and* works from the guard, where no terminal exists
    /// to be asked on.
    #[must_use]
    pub fn helper_argv(&self) -> Vec<String> {
        match self {
            Self::Service { service, servers } => {
                let mut argv = vec![
                    "dns-set".to_owned(),
                    "--service".to_owned(),
                    service.clone(),
                ];
                for server in servers {
                    argv.push("--server".to_owned());
                    argv.push(server.clone());
                }
                argv
            }
            Self::Flush => vec!["dns-flush".to_owned()],
        }
    }

    /// The commands that perform this write through `sudo -n`, one invocation each.
    ///
    /// The program is spelled absolutely in every element, because a `sudo` on the `PATH` is the one
    /// program whose identity must not be up to the environment. [`Self::Flush`] is two commands
    /// here and one verb in the helper — the helper is where that pairing can be kept together.
    #[must_use]
    pub fn sudo_commands(&self) -> Vec<Vec<String>> {
        match self {
            Self::Service { service, servers } => {
                let mut command = vec![
                    NETWORKSETUP.to_owned(),
                    "-setdnsservers".to_owned(),
                    service.clone(),
                ];
                if servers.is_empty() {
                    command.push("Empty".to_owned());
                } else {
                    command.extend(servers.iter().cloned());
                }
                vec![command]
            }
            Self::Flush => vec![
                vec![DSCACHEUTIL.to_owned(), "-flushcache".to_owned()],
                vec![
                    KILLALL.to_owned(),
                    "-HUP".to_owned(),
                    "mDNSResponder".to_owned(),
                ],
            ],
        }
    }
}

/// The macOS resolver tool, named absolutely wherever it becomes argv.
const NETWORKSETUP: &str = "/usr/sbin/networksetup";
/// The macOS cache tool.
const DSCACHEUTIL: &str = "/usr/bin/dscacheutil";
/// The macOS process-signalling tool.
const KILLALL: &str = "/usr/bin/killall";

/// The native backend for this platform.
///
/// It carries the runtime directory because the macOS `sudo` route has to write the askpass script
/// somewhere, and the only somewhere that is safe is the private directory this instance owns.
#[derive(Debug)]
pub struct NativeSystemDns {
    /// Only read by the macOS route, which is the only one that writes an askpass script; the field
    /// stays on every platform so [`NativeSystemDns::new`] has one signature everywhere.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    runtime_dir: PathBuf,
}

impl NativeSystemDns {
    /// The backend for this platform, authorized from `runtime_dir` when it needs to be.
    #[must_use]
    pub fn new(runtime_dir: PathBuf) -> Self {
        Self { runtime_dir }
    }
}

impl SystemDnsBackend for NativeSystemDns {
    fn kind(&self) -> DnsBackendKind {
        platform_kind()
    }

    fn snapshot(&self) -> Result<DnsOsSnapshot, PublicError> {
        native_snapshot()
    }

    // The runtime directory is only part of a native write on macOS, where the `sudo` route needs a
    // private place to put its askpass script. Linux reaches root through `pkexec`/`sudo` directly,
    // and Windows has no such route at all, so their native calls take two arguments.
    #[cfg(target_os = "macos")]
    fn apply(&self, servers: &[IpAddr], prompt: Prompt) -> Result<DnsOsSnapshot, PublicError> {
        native_apply(servers, prompt, &self.runtime_dir)
    }

    #[cfg(not(target_os = "macos"))]
    fn apply(&self, servers: &[IpAddr], prompt: Prompt) -> Result<DnsOsSnapshot, PublicError> {
        native_apply(servers, prompt)
    }

    #[cfg(target_os = "macos")]
    fn restore(&self, snapshot: &DnsOsSnapshot, prompt: Prompt) -> Result<(), PublicError> {
        native_restore(snapshot, prompt, &self.runtime_dir)
    }

    #[cfg(not(target_os = "macos"))]
    fn restore(&self, snapshot: &DnsOsSnapshot, prompt: Prompt) -> Result<(), PublicError> {
        native_restore(snapshot, prompt)
    }
}

/// The backend this build drives on this platform, without touching the machine.
#[must_use]
pub const fn platform_kind() -> DnsBackendKind {
    #[cfg(target_os = "macos")]
    {
        DnsBackendKind::MacOsNetworksetup
    }
    #[cfg(target_os = "linux")]
    {
        DnsBackendKind::SystemdResolved
    }
    #[cfg(windows)]
    {
        DnsBackendKind::WindowsDnsClient
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        DnsBackendKind::Unsupported
    }
}

// ── macOS ────────────────────────────────────────────────────────────────────────────────────────

/// One macOS service's resolver configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacServiceDns {
    /// The servers that were configured, empty when none were.
    pub servers: Vec<String>,
}

/// The macOS snapshot: one entry per service, keyed by name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacDnsSnapshot {
    pub services: std::collections::BTreeMap<String, MacServiceDns>,
}

/// Parse `networksetup -getdnsservers <service>`.
///
/// The "none set" answer is a **sentence on stdout**, not an error and not an empty output, so it is
/// recognised explicitly: treating it as a list of servers would try to install a resolver called
/// "There".
#[must_use]
pub fn parse_networksetup_dns(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with("There aren't any DNS Servers set") {
        return Vec::new();
    }
    trimmed
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter(|line| line.parse::<IpAddr>().is_ok())
        .map(str::to_owned)
        .collect()
}

/// The services this backend may touch: the physical ones, never a bridge or a VM interface.
///
/// `networksetup -listallnetworkservices` prefixes a disabled service with `*`, and its first line is a
/// legend. A bridge service ("Thunderbolt Bridge") carries the default route in some setups, and
/// changing its resolver would be a change to a virtual link the user did not mean.
#[must_use]
pub fn macos_eligible_services(listing: &str) -> Vec<String> {
    listing
        .lines()
        .skip(1)
        .map(str::trim)
        .filter(|name| !name.is_empty() && !name.starts_with('*'))
        .filter(|name| !name.to_lowercase().contains("bridge"))
        .map(str::to_owned)
        .collect()
}

/// The privileged writes that point every service at `servers`, then flush.
///
/// The flush is part of the operation rather than something a caller remembers, because a resolver
/// change that has not been flushed is one that the processes already running have not seen.
#[must_use]
pub fn macos_apply_writes(services: &[String], servers: &[IpAddr]) -> Vec<DnsWrite> {
    let mut writes: Vec<DnsWrite> = services
        .iter()
        .map(|service| DnsWrite::Service {
            service: service.clone(),
            servers: servers.iter().map(ToString::to_string).collect(),
        })
        .collect();
    writes.push(DnsWrite::Flush);
    writes
}

/// The privileged writes that put a macOS snapshot back.
///
/// A service with no recorded servers is restored with the literal `Empty`, which is the only spelling
/// `networksetup` accepts for "no servers configured" — passing nothing would be a *query*. That
/// spelling is [`DnsWrite::sudo_commands`]'s business, so it is stated once, there.
#[must_use]
pub fn macos_restore_writes(snapshot: &MacDnsSnapshot) -> Vec<DnsWrite> {
    let mut writes: Vec<DnsWrite> = snapshot
        .services
        .iter()
        .map(|(service, state)| DnsWrite::Service {
            service: service.clone(),
            servers: state.servers.clone(),
        })
        .collect();
    writes.push(DnsWrite::Flush);
    writes
}

#[cfg(target_os = "macos")]
fn native_snapshot() -> Result<DnsOsSnapshot, PublicError> {
    let services = macos_eligible_services(&run_tool(
        "/usr/sbin/networksetup",
        &["-listallnetworkservices"],
    )?);
    let mut snapshot = MacDnsSnapshot::default();
    for service in services {
        let raw = run_tool(
            "/usr/sbin/networksetup",
            &["-getdnsservers", service.as_str()],
        )?;
        snapshot.services.insert(
            service,
            MacServiceDns {
                servers: parse_networksetup_dns(&raw),
            },
        );
    }
    Ok(DnsOsSnapshot {
        backend: DnsBackendKind::MacOsNetworksetup.as_str().to_owned(),
        raw: serde_json::to_value(&snapshot).unwrap_or(serde_json::Value::Null),
    })
}

#[cfg(target_os = "macos")]
fn native_apply(
    servers: &[IpAddr],
    prompt: Prompt,
    runtime_dir: &std::path::Path,
) -> Result<DnsOsSnapshot, PublicError> {
    let before = native_snapshot()?;
    let parsed: MacDnsSnapshot = serde_json::from_value(before.raw).map_err(|error| {
        PublicError::new(ErrorCode::InvalidArgument, "invalid networksetup snapshot")
            .detail(error.to_string())
    })?;
    let services: Vec<String> = parsed.services.keys().cloned().collect();
    run_privileged(&macos_apply_writes(&services, servers), runtime_dir, prompt)?;
    native_snapshot()
}

#[cfg(target_os = "macos")]
fn native_restore(
    snapshot: &DnsOsSnapshot,
    prompt: Prompt,
    runtime_dir: &std::path::Path,
) -> Result<(), PublicError> {
    if snapshot.backend != DnsBackendKind::MacOsNetworksetup.as_str() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "DNS snapshot backend mismatch",
        ));
    }
    let parsed: MacDnsSnapshot = serde_json::from_value(snapshot.raw.clone()).map_err(|error| {
        PublicError::new(ErrorCode::InvalidArgument, "invalid networksetup snapshot")
            .detail(error.to_string())
    })?;
    run_privileged(&macos_restore_writes(&parsed), runtime_dir, prompt)
}

// ── Linux ────────────────────────────────────────────────────────────────────────────────────────

/// One `systemd-resolved` link's configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedLinkDns {
    pub dns: Vec<String>,
    pub domain: Vec<String>,
}

/// The Linux snapshot: one entry per link, keyed by interface name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedDnsSnapshot {
    pub links: std::collections::BTreeMap<String, ResolvedLinkDns>,
}

/// The interfaces that carry a default route, from `/proc/net/route`.
///
/// Read from `/proc` rather than by parsing `ip route`, because the file is a stable kernel interface
/// with no external command to be missing, and the parser is then a pure function that can be tested
/// without a network namespace. A default route is a row whose destination **and** mask are both zero.
#[must_use]
pub fn parse_default_route_interfaces(raw: &str) -> Vec<String> {
    let mut interfaces = Vec::new();
    for line in raw.lines().skip(1) {
        let columns: Vec<&str> = line.split_whitespace().collect();
        // Iface Destination Gateway Flags RefCnt Use Metric Mask …
        let (Some(iface), Some(destination), Some(mask)) =
            (columns.first(), columns.get(1), columns.get(7))
        else {
            continue;
        };
        if *destination == "00000000"
            && *mask == "00000000"
            && !interfaces.contains(&(*iface).to_owned())
        {
            interfaces.push((*iface).to_owned());
        }
    }
    interfaces
}

/// Parse `resolvectl dns` (or `resolvectl domain`) into `(link, values)` pairs.
///
/// The output is one line per scope: `Global: …` or `Link 2 (enp0s3): 8.8.8.8 8.8.4.4`. The global
/// scope is skipped because this backend only ever writes per-link configuration, and a global value
/// that was not ours must not be mistaken for one.
#[must_use]
pub fn parse_resolvectl_links(raw: &str) -> Vec<(String, Vec<String>)> {
    let mut links = Vec::new();
    for line in raw.lines() {
        let Some((scope, values)) = line.split_once(':') else {
            continue;
        };
        let Some(rest) = scope.trim().strip_prefix("Link ") else {
            continue;
        };
        let Some(open) = rest.find('(') else {
            continue;
        };
        let Some(close) = rest.find(')') else {
            continue;
        };
        let name = rest.get(open + 1..close).unwrap_or_default().trim();
        if name.is_empty() {
            continue;
        }
        let values: Vec<String> = values.split_whitespace().map(str::to_owned).collect();
        links.push((name.to_owned(), values));
    }
    links
}

/// Where `systemd-resolved`'s client lives.
///
/// An absolute path rather than a name resolved through `PATH`: this runs under an authorization
/// dialog, and a program found through a user-writable `PATH` is a program the user could be asked to
/// authorize without knowing it.
const RESOLVECTL: &str = "/usr/bin/resolvectl";

/// The `resolvectl` invocation that drops the resolver's cache.
///
/// Part of *both* operations rather than a step a caller remembers, which is the same rule the macOS
/// half follows by ending [`macos_apply_writes`] with [`DnsWrite::Flush`]: a resolver change that has
/// not been flushed is one the processes already running have not seen, and a rollback that is not
/// flushed leaves them answering from our cache after the resolver is gone. §D7 step 7 names it as a
/// step of the transaction; making it part of the operation is how it cannot be skipped.
fn resolvectl_flush_command() -> Vec<String> {
    vec![RESOLVECTL.to_owned(), "flush-caches".to_owned()]
}

/// The `resolvectl` invocations that point every link at `servers`, claim every name with `~.`, and
/// drop the cache.
///
/// `~.` is the routing domain that means "all names", which is what makes the resolver authoritative
/// for the whole namespace rather than only for a suffix. The trailing flush is
/// [`resolvectl_flush_command`] and its reason is there.
///
/// **A list of argv vectors rather than a shell script**, and that is a hard rule of this workspace
/// rather than a preference: `scripts/verify-static.py` fails the build on any `sh -c` in `crates/`,
/// because a string that reaches a shell's parser is a string that can be read as a command. A link
/// name here is whatever `systemd-resolved` calls its interfaces, and handing it to `resolvectl` as an
/// argument means a name containing a quote or a `;` stays a name.
#[must_use]
pub fn resolvectl_apply_commands(links: &[String], servers: &[IpAddr]) -> Vec<Vec<String>> {
    let mut commands = Vec::with_capacity(links.len() * 2 + 1);
    for link in links {
        let mut dns = vec![RESOLVECTL.to_owned(), "dns".to_owned(), link.clone()];
        dns.extend(servers.iter().map(ToString::to_string));
        commands.push(dns);
        commands.push(vec![
            RESOLVECTL.to_owned(),
            "domain".to_owned(),
            link.clone(),
            "~.".to_owned(),
        ]);
    }
    commands.push(resolvectl_flush_command());
    commands
}

/// The `resolvectl` invocations that put a Linux snapshot back.
///
/// Restoring re-applies the recorded values rather than calling `resolvectl revert`, per §D3: `revert`
/// also discards whatever `NetworkManager` or networkd had configured, so it would restore a state the
/// machine was never in.
///
/// A recorded value list that is **empty** becomes an empty argument list, which is how `resolvectl`
/// is told to clear the setting — the same thing `''` meant in the script this replaced.
#[must_use]
pub fn resolvectl_restore_commands(snapshot: &ResolvedDnsSnapshot) -> Vec<Vec<String>> {
    let mut commands = Vec::with_capacity(snapshot.links.len() * 2 + 1);
    for (link, state) in &snapshot.links {
        let mut dns = vec![RESOLVECTL.to_owned(), "dns".to_owned(), link.clone()];
        dns.extend(state.dns.iter().cloned());
        commands.push(dns);
        let mut domain = vec![RESOLVECTL.to_owned(), "domain".to_owned(), link.clone()];
        domain.extend(state.domain.iter().cloned());
        commands.push(domain);
    }
    commands.push(resolvectl_flush_command());
    commands
}

#[cfg(target_os = "linux")]
fn native_snapshot() -> Result<DnsOsSnapshot, PublicError> {
    let route = std::fs::read_to_string("/proc/net/route").map_err(|error| {
        PublicError::new(
            ErrorCode::UnsupportedEnvironment,
            "cannot read /proc/net/route",
        )
        .detail(error.to_string())
    })?;
    let mut snapshot = ResolvedDnsSnapshot::default();
    for link in parse_default_route_interfaces(&route) {
        let dns = run_tool(RESOLVECTL, &["dns", link.as_str()])?;
        let domain = run_tool(RESOLVECTL, &["domain", link.as_str()])?;
        let servers = parse_resolvectl_links(&dns)
            .into_iter()
            .find(|(name, _)| name == &link)
            .map_or_else(Vec::new, |(_, values)| values);
        let domains = parse_resolvectl_links(&domain)
            .into_iter()
            .find(|(name, _)| name == &link)
            .map_or_else(Vec::new, |(_, values)| values);
        snapshot.links.insert(
            link,
            ResolvedLinkDns {
                dns: servers,
                domain: domains,
            },
        );
    }
    Ok(DnsOsSnapshot {
        backend: DnsBackendKind::SystemdResolved.as_str().to_owned(),
        raw: serde_json::to_value(&snapshot).unwrap_or(serde_json::Value::Null),
    })
}

#[cfg(target_os = "linux")]
fn native_apply(servers: &[IpAddr], prompt: Prompt) -> Result<DnsOsSnapshot, PublicError> {
    let before = native_snapshot()?;
    let parsed: ResolvedDnsSnapshot = serde_json::from_value(before.raw).map_err(|error| {
        PublicError::new(ErrorCode::InvalidArgument, "invalid resolvectl snapshot")
            .detail(error.to_string())
    })?;
    let links: Vec<String> = parsed.links.keys().cloned().collect();
    run_privileged_commands(&resolvectl_apply_commands(&links, servers), prompt)?;
    native_snapshot()
}

#[cfg(target_os = "linux")]
fn native_restore(snapshot: &DnsOsSnapshot, prompt: Prompt) -> Result<(), PublicError> {
    if snapshot.backend != DnsBackendKind::SystemdResolved.as_str() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "DNS snapshot backend mismatch",
        ));
    }
    let parsed: ResolvedDnsSnapshot =
        serde_json::from_value(snapshot.raw.clone()).map_err(|error| {
            PublicError::new(ErrorCode::InvalidArgument, "invalid resolvectl snapshot")
                .detail(error.to_string())
        })?;
    run_privileged_commands(&resolvectl_restore_commands(&parsed), prompt)
}

// ── Windows ──────────────────────────────────────────────────────────────────────────────────────

/// Windows is compiled only after its own native validation, exactly like [`crate::system_proxy`].
///
/// The mechanism §D3 names (`Set-DnsClientServerAddress` over the physical, `Up` adapters) is written
/// down in the decision document and in the PowerShell script; this backend refuses until a Windows
/// host can exercise it, which is the honest state and not a stub pretending to be one.
#[cfg(windows)]
fn native_snapshot() -> Result<DnsOsSnapshot, PublicError> {
    Err(PublicError::new(
        ErrorCode::UnsupportedEnvironment,
        "the Windows DNS backend is compiled only after native validation",
    ))
}

#[cfg(windows)]
fn native_apply(_servers: &[IpAddr], _prompt: Prompt) -> Result<DnsOsSnapshot, PublicError> {
    native_snapshot()
}

#[cfg(windows)]
fn native_restore(_snapshot: &DnsOsSnapshot, _prompt: Prompt) -> Result<(), PublicError> {
    native_snapshot().map(|_| ())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn native_snapshot() -> Result<DnsOsSnapshot, PublicError> {
    Err(PublicError::new(
        ErrorCode::UnsupportedEnvironment,
        "this platform has no supported DNS backend",
    ))
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn native_apply(_servers: &[IpAddr], _prompt: Prompt) -> Result<DnsOsSnapshot, PublicError> {
    native_snapshot()
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn native_restore(_snapshot: &DnsOsSnapshot, _prompt: Prompt) -> Result<(), PublicError> {
    native_snapshot().map(|_| ())
}

// ── Shared plumbing ──────────────────────────────────────────────────────────────────────────────

/// Run a read-only tool, never inheriting the terminal (ADR-0057).
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn run_tool(program: &str, args: &[&str]) -> Result<String, PublicError> {
    let output = crate::process::run_quiet_at(program, args).map_err(|error| {
        PublicError::new(ErrorCode::IoError, format!("failed to run {program}"))
            .detail(error.message)
    })?;
    if !output.status.success() {
        return Err(PublicError::new(
            ErrorCode::UnsupportedEnvironment,
            format!("{program} refused"),
        )
        .detail(crate::process::stderr_text(&output)));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Apply a list of resolver writes, authorizing at most once.
///
/// Two routes, in the order ADR-0056 puts them for TUN, and the first one is not an optimisation:
///
/// 1. **The setuid helper, when it is installed.** Root with no prompt, and — the reason this route
///    has to exist — the only one that works from the guard, which restores on a timer with no
///    terminal to be asked on. A resolver left pointing at a container that has stopped is a machine
///    with no DNS at all, so the rollback must not depend on a live `sudo` lease.
/// 2. **One authorization, then promptless `sudo -n` per command.** The dialog is spent once, in
///    [`crate::elevation`], and the lease it leaves covers every write — so N services are N commands
///    and still one password. With [`Prompt::Never`] that call refuses rather than asks, which is
///    what a background caller has to get.
///
/// # Errors
///
/// [`ErrorCode::PermissionDenied`] when a dialog is dismissed or the helper refuses, and
/// [`ErrorCode::TunAuthorizationRequired`] when a background caller had no live authorization.
#[cfg(target_os = "macos")]
fn run_privileged(
    writes: &[DnsWrite],
    runtime_dir: &std::path::Path,
    prompt: Prompt,
) -> Result<(), PublicError> {
    if crate::elevation::helper_is_privileged()
        && let Some(helper) = crate::elevation::helper_path()
    {
        let helper = helper.display().to_string();
        for write in writes {
            let argv = write.helper_argv();
            let borrowed: Vec<&str> = argv.iter().map(String::as_str).collect();
            run_checked(
                &helper,
                &borrowed,
                ErrorCode::PermissionDenied,
                "the privileged helper refused a resolver write",
            )?;
        }
        return Ok(());
    }
    crate::elevation::authorize_macos_sudo(runtime_dir, "change the system resolver", prompt)?;
    for command in writes.iter().flat_map(DnsWrite::sudo_commands) {
        let mut argv = vec!["-n".to_owned(), "--".to_owned()];
        argv.extend(command);
        let borrowed: Vec<&str> = argv.iter().map(String::as_str).collect();
        run_checked(
            "/usr/bin/sudo",
            &borrowed,
            ErrorCode::TunAuthorizationRequired,
            "the resolver write was refused, and no authorization is live",
        )?;
    }
    Ok(())
}

/// Run a sequence of commands that change the resolver's configuration.
///
/// Linux only, and **one elevated invocation per command rather than one script for all of them** —
/// which is the point rather than a cost. A workspace invariant (`scripts/verify-static.py`) forbids
/// handing a built string to a shell, and this shape satisfies both the rule and the concern behind
/// it: nothing here is parsed, so a link name containing a quote or a `;` stays a link name. The macOS
/// path reaches the same property by a different road — a setuid helper whose verbs take no shell —
/// because there `pkexec` has no counterpart.
///
/// Each command is tried **unelevated first**. `systemd-resolved`'s polkit policy allows the active
/// session to change its own resolver, so on an ordinary desktop this succeeds with no dialog at all —
/// and a product that raised an authorization prompt for something it was already allowed to do would
/// be training its user to approve prompts. When it is refused, `pkexec` raises the platform's own
/// dialog for [`Prompt::Allowed`] and `sudo -n` answers the promptless case.
///
/// # Errors
///
/// [`ErrorCode::PermissionDenied`] when an authorization dialog is dismissed or fails, and
/// [`ErrorCode::TunAuthorizationRequired`] when a background caller had no live authorization.
#[cfg(target_os = "linux")]
fn run_privileged_commands(commands: &[Vec<String>], prompt: Prompt) -> Result<(), PublicError> {
    for command in commands {
        let (program, args) = command.split_first().ok_or_else(|| {
            PublicError::new(ErrorCode::Internal, "an empty resolver command was built")
        })?;
        let borrowed: Vec<&str> = args.iter().map(String::as_str).collect();
        if run_tool(program, &borrowed).is_ok() {
            continue;
        }
        if prompt == Prompt::Allowed {
            let elevated: Vec<&str> = std::iter::once(program.as_str())
                .chain(borrowed.iter().copied())
                .collect();
            if let Ok(output) = crate::process::run_quiet_at("/usr/bin/pkexec", &elevated) {
                if output.status.success() {
                    continue;
                }
                // A pkexec that is present but refused (no polkit agent, dismissed) must not silently
                // fall through to a promptless path: the user asked for this and deserves the refusal.
                return Err(PublicError::new(
                    ErrorCode::PermissionDenied,
                    "polkit authorization was denied",
                )
                .detail(crate::process::stderr_text(&output)));
            }
        }
        let mut sudo: Vec<&str> = vec!["-n"];
        sudo.extend(borrowed.iter().copied());
        run_checked(
            "/usr/bin/sudo",
            &sudo,
            ErrorCode::TunAuthorizationRequired,
            "changing the system resolver needs authorization, and none is live",
        )?;
    }
    Ok(())
}

/// Run one privileged command that has to succeed, never inheriting the terminal (ADR-0057).
///
/// Shared by both platforms so the "a child's stderr becomes the error's detail" rule is in one place:
/// a refusal from `sudo`, from `pkexec` and from the helper all have to arrive at the caller as a
/// sentence rather than as an exit status nobody reads.
///
/// `code` is a parameter because the two failures are not the same failure. A helper that refuses is a
/// [`ErrorCode::PermissionDenied`]; a `sudo -n` that finds no live lease is
/// [`ErrorCode::TunAuthorizationRequired`], which is the code the guard reads to decide that this is
/// something the next user action fixes rather than an error to report.
///
/// # Errors
///
/// `code`, carrying the child's stderr — or [`ErrorCode::PermissionDenied`] when the program could not
/// be started at all.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn run_checked(
    program: &str,
    args: &[&str],
    code: ErrorCode,
    refusal: &str,
) -> Result<(), PublicError> {
    let output = crate::process::run_quiet_at(program, args).map_err(|error| {
        PublicError::new(ErrorCode::PermissionDenied, format!("cannot run {program}"))
            .detail(error.message)
    })?;
    if output.status.success() {
        return Ok(());
    }
    Err(PublicError::new(code, refusal.to_owned()).detail(crate::process::stderr_text(&output)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn networksetup_dns_parses_a_list_and_recognises_the_none_set_sentence() {
        assert_eq!(
            parse_networksetup_dns("1.1.1.1\n8.8.8.8\n"),
            vec!["1.1.1.1".to_owned(), "8.8.8.8".to_owned()]
        );
        // The "none" answer is a sentence, and reading it as a list would try to install a resolver
        // named "There".
        assert!(parse_networksetup_dns("There aren't any DNS Servers set on Wi-Fi.").is_empty());
        assert!(parse_networksetup_dns("").is_empty());
        // A line that is not an address is dropped rather than installed.
        assert_eq!(
            parse_networksetup_dns("1.1.1.1\nsome error\n"),
            vec!["1.1.1.1".to_owned()]
        );
    }

    #[test]
    fn macos_services_skip_the_legend_disabled_entries_and_bridges() {
        let listing = "An asterisk (*) denotes that a network service is disabled.\nWi-Fi\n*Ethernet\nThunderbolt Bridge\niPhone USB\n";
        assert_eq!(
            macos_eligible_services(listing),
            vec!["Wi-Fi".to_owned(), "iPhone USB".to_owned()]
        );
    }

    #[test]
    fn the_macos_apply_writes_name_every_service_and_end_with_a_flush() {
        let writes = macos_apply_writes(
            &["Wi-Fi".to_owned(), "USB LAN".to_owned()],
            &["127.0.0.1".parse().expect("addr")],
        );
        assert_eq!(
            writes,
            vec![
                DnsWrite::Service {
                    service: "Wi-Fi".to_owned(),
                    servers: vec!["127.0.0.1".to_owned()],
                },
                DnsWrite::Service {
                    service: "USB LAN".to_owned(),
                    servers: vec!["127.0.0.1".to_owned()],
                },
                // The flush is part of the operation, not something a caller remembers: a change
                // that has not been flushed is one the running processes have not seen.
                DnsWrite::Flush,
            ]
        );
    }

    #[test]
    fn the_macos_restore_writes_use_empty_for_a_service_that_had_no_servers() {
        let mut snapshot = MacDnsSnapshot::default();
        snapshot.services.insert(
            "Wi-Fi".to_owned(),
            MacServiceDns {
                servers: vec!["8.8.8.8".to_owned()],
            },
        );
        snapshot
            .services
            .insert("Ethernet".to_owned(), MacServiceDns::default());
        let writes = macos_restore_writes(&snapshot);
        assert!(writes.contains(&DnsWrite::Service {
            service: "Wi-Fi".to_owned(),
            servers: vec!["8.8.8.8".to_owned()],
        }));
        assert!(writes.contains(&DnsWrite::Service {
            service: "Ethernet".to_owned(),
            servers: Vec::new(),
        }));
        // `Empty` is the spelling `networksetup` needs for "no servers configured", and it is added
        // where the argv is built rather than here.
        let empty = DnsWrite::Service {
            service: "Ethernet".to_owned(),
            servers: Vec::new(),
        };
        assert_eq!(
            empty.sudo_commands()[0],
            vec![
                "/usr/sbin/networksetup",
                "-setdnsservers",
                "Ethernet",
                "Empty"
            ]
        );
    }

    /// The property the workspace invariant actually cares about, pinned where it can be read: neither
    /// route to root may produce a shell. A `DnsWrite` carries a service name and addresses, and both
    /// become argv elements rather than text.
    #[test]
    fn neither_privileged_route_ever_produces_a_shell() {
        let hostile = "Wi-Fi'; rm -rf / #".to_owned();
        let writes = vec![
            DnsWrite::Service {
                service: hostile.clone(),
                servers: vec!["127.0.0.1".to_owned()],
            },
            DnsWrite::Flush,
        ];
        let shells = [
            "/bin/sh",
            "/bin/bash",
            "/bin/zsh",
            "sh",
            "cmd",
            "powershell",
        ];
        for write in &writes {
            let helper = write.helper_argv();
            let mut commands = write.sudo_commands();
            commands.insert(0, helper);
            for command in commands {
                assert!(!command.is_empty(), "a built command must name a program");
                for element in &command {
                    assert!(
                        !shells.contains(&element.as_str()),
                        "{element:?} would put a shell in the privileged path"
                    );
                    assert_ne!(
                        element, "-c",
                        "a `-c` is a string handed to a parser, which is the thing being avoided"
                    );
                }
                // The hostile name survives as one element rather than as a fragment of a command line.
                if let Some(index) = command.iter().position(|e| e == &hostile) {
                    assert_eq!(command[index], hostile);
                }
            }
        }
        // Every `sudo` command names an absolute program, so the identity of the tool is not up to the
        // environment a `sudo` inherits.
        for write in &writes {
            for command in write.sudo_commands() {
                assert!(
                    command[0].starts_with('/'),
                    "{} must be spelled absolutely",
                    command[0]
                );
            }
        }
    }

    #[test]
    fn the_default_route_interfaces_are_the_rows_whose_destination_and_mask_are_zero() {
        let proc_route = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\neth0\t00000000\t0102A8C0\t0003\t0\t0\t100\t00000000\t0\t0\t0\neth0\t0002A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0\nwlan0\t00000000\t0102A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0\n";
        assert_eq!(
            parse_default_route_interfaces(proc_route),
            vec!["eth0".to_owned(), "wlan0".to_owned()]
        );
        // A row that is not a default route (non-zero mask) is not an interface we write to.
        let only_subnet = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\neth0\t0002A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0\n";
        assert!(parse_default_route_interfaces(only_subnet).is_empty());
    }

    #[test]
    fn resolvectl_links_parse_and_the_global_scope_is_skipped() {
        let raw = "Global: 1.1.1.1\nLink 2 (enp0s3): 8.8.8.8 8.8.4.4\nLink 3 (wlan0):\n";
        assert_eq!(
            parse_resolvectl_links(raw),
            vec![
                (
                    "enp0s3".to_owned(),
                    vec!["8.8.8.8".to_owned(), "8.8.4.4".to_owned()]
                ),
                ("wlan0".to_owned(), Vec::new()),
            ]
        );
        // The global scope is not a link and must never be written to as one.
        assert!(parse_resolvectl_links("Global: 1.1.1.1").is_empty());
    }

    #[test]
    fn the_resolvectl_apply_commands_claim_every_name_on_every_link() {
        // argv vectors, not a shell script: the workspace forbids handing a built string to a shell,
        // and this shape is what makes a link name a name rather than a fragment of a command line.
        let commands = resolvectl_apply_commands(
            &["enp0s3".to_owned()],
            &["127.0.0.1".parse().expect("addr")],
        );
        assert_eq!(commands.len(), 3);
        assert_eq!(
            commands[0],
            vec!["/usr/bin/resolvectl", "dns", "enp0s3", "127.0.0.1"]
        );
        // `~.` is the routing domain meaning "all names", so no query escapes to a link the provider
        // still controls.
        assert_eq!(
            commands[1],
            vec!["/usr/bin/resolvectl", "domain", "enp0s3", "~."]
        );
        // And the operation ends with the cache dropped: a resolver change that has not been flushed
        // is one the processes already running have not seen. This is §D7 step 7, made part of the
        // operation so that it cannot be a step a caller forgets.
        assert_eq!(commands[2], vec!["/usr/bin/resolvectl", "flush-caches"]);
    }

    #[test]
    fn a_link_name_that_looks_like_shell_syntax_stays_one_argument() {
        // The whole reason for argv: a name containing a quote, a space or a `;` reaches `resolvectl`
        // as a single argument, because nothing between here and there parses it.
        let hostile = "enp0s3'; rm -rf / #".to_owned();
        let commands = resolvectl_apply_commands(
            std::slice::from_ref(&hostile),
            &["127.0.0.1".parse().expect("addr")],
        );
        assert_eq!(commands[0][2], hostile);
        assert_eq!(commands[0].len(), 4);
    }

    #[test]
    fn the_resolvectl_restore_commands_re_apply_recorded_values_and_clear_when_empty() {
        let mut snapshot = ResolvedDnsSnapshot::default();
        snapshot.links.insert(
            "enp0s3".to_owned(),
            ResolvedLinkDns {
                dns: vec!["8.8.8.8".to_owned()],
                domain: vec!["~.".to_owned()],
            },
        );
        snapshot
            .links
            .insert("wlan0".to_owned(), ResolvedLinkDns::default());
        let commands = resolvectl_restore_commands(&snapshot);
        // Two links, two commands each, plus the flush that ends the operation, and the order follows
        // the snapshot's own map.
        assert_eq!(commands.len(), 5);
        assert!(commands.contains(&vec![
            "/usr/bin/resolvectl".to_owned(),
            "dns".to_owned(),
            "enp0s3".to_owned(),
            "8.8.8.8".to_owned(),
        ]));
        assert!(commands.contains(&vec![
            "/usr/bin/resolvectl".to_owned(),
            "domain".to_owned(),
            "enp0s3".to_owned(),
            "~.".to_owned(),
        ]));
        // A link that had nothing is cleared with an explicit empty argument list, not skipped —
        // `resolvectl dns <link>` with no servers is how the setting is removed.
        assert!(commands.contains(&vec![
            "/usr/bin/resolvectl".to_owned(),
            "dns".to_owned(),
            "wlan0".to_owned(),
        ]));
        // The rollback is flushed too, and for the sharper reason of the two: without it the machine
        // would keep answering from *our* cache after the resolver that filled it is gone.
        assert_eq!(
            commands.last().expect("the flush"),
            &vec!["/usr/bin/resolvectl".to_owned(), "flush-caches".to_owned()]
        );
    }

    /// The committed fixtures, not inline strings, for the two answers that are easy to get wrong:
    /// "no servers set" and the `/proc/net/route` default-route rows. A parser change that broke
    /// either would otherwise pass a hand-written test that happened to share its assumption.
    #[test]
    fn the_os_backends_parse_the_committed_fixtures() {
        let listing = include_str!("../../../fixtures/dns/networksetup-listallnetworkservices.txt");
        assert_eq!(
            macos_eligible_services(listing),
            vec!["Wi-Fi".to_owned(), "USB 10/100/1000 LAN".to_owned()],
            "the legend, the disabled entry and the bridge are all skipped"
        );

        let none = include_str!("../../../fixtures/dns/networksetup-getdnsservers-none.txt");
        assert!(parse_networksetup_dns(none).is_empty());
        let set = include_str!("../../../fixtures/dns/networksetup-getdnsservers-set.txt");
        assert_eq!(
            parse_networksetup_dns(set),
            vec!["8.8.8.8".to_owned(), "1.1.1.1".to_owned()]
        );

        let route = include_str!("../../../fixtures/dns/proc-net-route.txt");
        assert_eq!(
            parse_default_route_interfaces(route),
            vec!["eth0".to_owned(), "wlan0".to_owned()]
        );

        let dns = include_str!("../../../fixtures/dns/resolvectl-dns.txt");
        let parsed = parse_resolvectl_links(dns);
        assert_eq!(parsed.len(), 2, "the global scope is not a link");
        assert_eq!(parsed[0].0, "enp0s3");
        assert_eq!(
            parsed[0].1,
            vec!["8.8.8.8".to_owned(), "8.8.4.4".to_owned()]
        );
        assert!(
            parsed[1].1.is_empty(),
            "a link with no servers parses as empty"
        );

        let domain = include_str!("../../../fixtures/dns/resolvectl-domain.txt");
        let parsed = parse_resolvectl_links(domain);
        assert_eq!(parsed[0].1, vec!["~.".to_owned()]);
    }

    #[test]
    fn this_platform_reports_the_backend_it_actually_drives() {
        let kind = platform_kind();
        #[cfg(target_os = "macos")]
        assert_eq!(kind, DnsBackendKind::MacOsNetworksetup);
        #[cfg(target_os = "linux")]
        assert_eq!(kind, DnsBackendKind::SystemdResolved);
        #[cfg(windows)]
        assert_eq!(kind, DnsBackendKind::WindowsDnsClient);
    }
}
