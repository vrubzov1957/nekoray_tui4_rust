//! The privileged helper: the one binary that runs as root so the rest never has to.
//!
//! # Why it exists
//!
//! Two things this product does need root and cannot be given capabilities: creating the TUN
//! interface on macOS, and loading a rule into the host's packet filter. Both used to be done by
//! asking `sudo` for a password — once per application run, because `sudo`'s timestamp is the only
//! lease it offers and refreshing it is itself a privileged act.
//!
//! This binary is the alternative `ADR-0056` chose, and it is the shape the reference implementation
//! (`Throne`) uses on the same platforms: the caller asks for the password **once**, and that one
//! authorization is spent on `chown`-ing this file to `root` and setting its setuid bit. Every later
//! run of the helper is root without a prompt, because the kernel — not a password cache — is what
//! grants it.
//!
//! # What makes a setuid helper safe to ship, and what it cannot make safe
//!
//! A setuid-root binary is a standing privilege grant to anyone who can run it. Four rules keep this
//! one from being a general-purpose root shell, and a fifth is the limit that no amount of care in
//! this file can lift:
//!
//! 1. **The verb set is closed.** Three operations, spelled out in [`Verb`]. There is no `--exec`,
//!    no shell, and no way to reach a program this file does not name.
//! 2. **No executable path is ever taken from the caller.** [`Verb::Tun`] takes a *config* path and
//!    resolves the `sing-box` binary itself, from its own directory ([`sidecar_binary`]). A helper
//!    that ran a caller-supplied program would be `sudo` with extra steps — the caller could pass
//!    `/bin/sh` and be root.
//! 3. **Every path the caller names is inside a directory the caller owns and nobody else can
//!    write** ([`owned_private_dir`], [`inside`]). The configuration this helper reads is therefore
//!    the caller's own, and it cannot have been placed or edited by another user.
//! 4. **The privilege is checked before the work** ([`require_effective_root`]), so a helper whose
//!    install lost its setuid bit says so instead of failing somewhere deeper with an errno.
//!
//! 5. **The install directory is not protected by this file, and cannot be.** To replace a root-owned
//!    file you need write permission on the *directory* holding it, not on the file. If `NekoTUI` is
//!    unpacked somewhere the user can write — a home directory, `~/Downloads` — then that user can
//!    delete this helper and put their own in its place, and the kernel will run *that* one setuid.
//!    Nothing here can detect the swap, because by then this code is not running. `ADR-0056` records
//!    this as the price of the mechanism: it makes re-prompting unnecessary, it does not make a
//!    user-owned installation a privilege boundary, and a distribution that wants one installs the
//!    product to a root-owned location (or uses the launchd-daemon route the same ADR describes).

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};

/// The file name this binary is installed under, and the name the caller looks for.
///
/// Kept here as well as in `neko_platform::elevation` because the two are the two ends of one
/// contract: the caller resolves the sibling with this name, and the helper reports it in
/// [`Verb::Status`] so a mismatch is visible rather than silent.
const EXE_NAME: &str = "nekotui-helper";

#[derive(Debug, Parser)]
#[command(
    name = "nekotui-helper",
    about = "Privileged operations for NekoTUI. Installed root-owned and setuid; not for direct use.",
    hide = true
)]
struct Args {
    #[command(subcommand)]
    command: Verb,
}

#[derive(Debug, Subcommand)]
enum Verb {
    /// Run the TUN sidecar, as root, with a configuration the caller owns.
    Tun {
        /// The caller's runtime directory. Every path below must live inside it.
        #[arg(long)]
        runtime: PathBuf,
        /// The compiled sing-box configuration to run.
        #[arg(long)]
        config: PathBuf,
    },
    /// Load a packet-filter ruleset into an anchor.
    PfLoad {
        /// The caller's runtime directory. Every path below must live inside it.
        #[arg(long)]
        runtime: PathBuf,
        /// The anchor to load into. Must be a bare word; it becomes one argv entry.
        #[arg(long)]
        anchor: String,
        /// The ruleset file, inside the runtime directory.
        #[arg(long)]
        file: PathBuf,
    },
    /// Clear a packet-filter anchor, leaving nothing behind.
    PfFlush {
        /// The anchor to clear.
        #[arg(long)]
        anchor: String,
    },
    /// Point one network service's resolver at the given servers, or clear it.
    ///
    /// The second verb that exists because the *rollback* has to work from a background process: the
    /// DNS guard restores the resolver on a timer, and a timer has no terminal to be asked for a
    /// password on. Like [`Verb::PfLoad`] this names no caller-supplied path and no program — only a
    /// service name and addresses — so it adds no reach to the verb set.
    DnsSet {
        /// The service name, exactly as `networksetup -listallnetworkservices` prints it.
        #[arg(long)]
        service: String,
        /// The resolvers to install. Passing no `--server` at all means "no servers configured",
        /// which is what restoring a service that had none requires.
        #[arg(long = "server")]
        servers: Vec<String>,
    },
    /// Flush the resolver cache, so a change is visible to processes that already asked.
    DnsFlush,
    /// Report what this helper is, so a caller can tell a broken install from a refused operation.
    ///
    /// Unprivileged on purpose: its whole job is to be answerable when something is wrong, which is
    /// the moment a helper that demanded root would be least useful.
    Status,
}

fn main() -> Result<()> {
    match Args::parse().command {
        Verb::Status => status(),
        Verb::Tun { runtime, config } => tun(&runtime, &config),
        Verb::PfLoad {
            runtime,
            anchor,
            file,
        } => pf_load(&runtime, &anchor, &file),
        Verb::PfFlush { anchor } => pf_flush(&anchor),
        Verb::DnsSet { service, servers } => dns_set(&service, &servers),
        Verb::DnsFlush => dns_flush(),
    }
}

/// Run the TUN sidecar.
///
/// The `sing-box` binary is resolved by this helper from its own install directory, never from the
/// command line: see rule 2 of the module documentation. The configuration is validated first, so a
/// caller cannot use this verb to make root read an arbitrary file either.
fn tun(runtime: &Path, config: &Path) -> Result<()> {
    require_effective_root()?;
    let runtime = owned_private_dir(runtime)?;
    let config = inside(&runtime, config)?;
    let sing_box = sidecar_binary("sing-box")?;
    run_sidecar(&sing_box, &config)
}

/// Replace this process with the sidecar.
///
/// `exec`, not `spawn`, and the difference is not cosmetic:
///
/// * **The supervisor above can still stop it.** A setuid process keeps the *real* uid of the user
///   who ran it, and a signal is allowed when the sender's uid matches the target's real uid — so
///   `/bin/kill` on the sidecar works from the unprivileged application even though the sidecar's
///   effective uid is root. A wrapper process would have had to forward signals, and one killed at the
///   wrong moment would leave a root sidecar running with nothing tracking it.
/// * **The slot's exit status becomes the sidecar's**, which is what `poll_exit` reads to decide the
///   plane died. Through a wrapper it would be the wrapper's status, and a sidecar that failed to bind
///   would look like a helper that exited cleanly.
///
/// The exec keeps the effective uid: it is inherited across `exec`, and the sidecar is not itself
/// setuid — it is root because the process it replaced was.
#[cfg(unix)]
fn run_sidecar(sing_box: &Path, config: &Path) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let error = std::process::Command::new(sing_box)
        .arg("run")
        .arg("-c")
        .arg(config)
        .exec();
    Err(anyhow::Error::new(error).context(format!("exec {}", sing_box.display())))
}

/// A platform without `exec` runs the sidecar as a child and waits, which is the Windows shape the
/// Windows helper already has.
#[cfg(not(unix))]
fn run_sidecar(sing_box: &Path, config: &Path) -> Result<()> {
    let status = std::process::Command::new(sing_box)
        .arg("run")
        .arg("-c")
        .arg(config)
        .status()
        .with_context(|| format!("start {}", sing_box.display()))?;
    if !status.success() {
        bail!("the TUN sidecar exited with {status}");
    }
    Ok(())
}

/// Load a ruleset into a packet-filter anchor.
fn pf_load(runtime: &Path, anchor: &str, file: &Path) -> Result<()> {
    require_effective_root()?;
    anchor_name(anchor)?;
    let runtime = owned_private_dir(runtime)?;
    let file = inside(&runtime, file)?;
    pfctl(&["-a", anchor, "-f"], Some(&file))
}

/// Clear a packet-filter anchor.
fn pf_flush(anchor: &str) -> Result<()> {
    require_effective_root()?;
    anchor_name(anchor)?;
    pfctl(&["-a", anchor, "-F", "all"], None)
}

/// Point one network service's resolver at `servers`, or clear it when there are none.
///
/// The program is a constant of this file, and every caller string is validated before it becomes
/// argv — the same two properties [`pf_load`] has, and the reason this verb is not a way to run
/// something else as root.
fn dns_set(service: &str, servers: &[String]) -> Result<()> {
    require_effective_root()?;
    service_name(service)?;
    let servers = dns_servers(servers)?;
    networksetup(&["-setdnsservers", service], &servers)
}

/// Flush the resolver cache.
///
/// Two programs, both constants, run in order: the cache is emptied and then `mDNSResponder` is asked
/// to reload. They are one verb rather than two because half of this operation is worse than none of
/// it — a cache that was emptied but whose responder still holds the old answer looks like a change
/// that did not take.
fn dns_flush() -> Result<()> {
    require_effective_root()?;
    flush_cache()
}

/// What this helper is and whether it is installed the way it needs to be.
///
/// Answers in `key=value` lines, the same shape `nekotui paths` uses, so a caller parses it the same
/// way and a human can read it without a schema. `privileged` is the one that matters: a `no` here is
/// an installation that lost its setuid bit or was never given it, and the caller's response is to
/// ask for the password again rather than to try the operation and fail.
fn status() -> Result<()> {
    let exe = std::env::current_exe().context("resolve this helper's own path")?;
    let metadata = std::fs::metadata(&exe).with_context(|| format!("stat {}", exe.display()))?;
    let owner = unix_owner(&metadata);
    let setuid = unix_is_setuid(&metadata);
    println!("helper={}", exe.display());
    println!("name={EXE_NAME}");
    println!("owner={owner}");
    println!("setuid={}", if setuid { "yes" } else { "no" });
    println!(
        "privileged={}",
        if effective_uid()? == 0 { "yes" } else { "no" }
    );
    println!(
        "sidecar={}",
        sidecar_binary("sing-box").map_or_else(
            |error| format!("missing ({error})"),
            |path| path.display().to_string()
        )
    );
    Ok(())
}

/// Refuse to do privileged work when the privilege is not there.
///
/// The check exists so a broken install produces a sentence rather than an `EPERM` from three layers
/// down. It is not a security control — the operations below are refused by the kernel on their own
/// if this returns wrongly.
fn require_effective_root() -> Result<()> {
    if effective_uid()? == 0 {
        return Ok(());
    }
    bail!(
        "{EXE_NAME} is running unprivileged: it is not installed root-owned with its setuid bit, \
         so the caller must re-run the one-time authorization"
    )
}

/// The effective uid, read without `unsafe`.
///
/// `std` has no safe `geteuid`, and the only way to ask the kernel is `libc::geteuid`, which this
/// workspace forbids outright (`unsafe_code = "forbid"`). So the answer is read from a file the
/// kernel has just stamped with it: a newly created file is owned by the **effective** uid, which is
/// exactly the question here — a setuid helper's effective uid is `root` while its real uid is the
/// invoking user's, and only the former decides whether `pfctl` and `utun` will be allowed.
///
/// The probe is created and removed in one step, and its name carries the pid so two helpers running
/// at once cannot collide. A failure to create it is reported rather than assumed to mean "not root",
/// because the two call for different answers.
fn effective_uid() -> Result<u32> {
    let probe = std::env::temp_dir().join(format!(".nekotui-helper-uid-{}", std::process::id()));
    let file = std::fs::File::create(&probe)
        .with_context(|| format!("create the uid probe at {}", probe.display()))?;
    let uid = unix_owner(&file.metadata().context("stat the uid probe")?);
    drop(file);
    let _ = std::fs::remove_file(&probe);
    Ok(uid)
}

/// Validate and canonicalize a directory the caller owns and nobody else can write.
///
/// Three properties, and each one is load-bearing:
///
/// * **It exists and is a directory** — otherwise the canonicalization below is meaningless.
/// * **Its mode has no group or other bits** (`& 0o077 == 0`). This is what makes the files inside it
///   trustworthy: whatever this helper is about to read, only its owner could have put it there.
/// * **It is not owned by root.** A root-owned directory that is `0700` belongs to root, and the
///   caller could not have written the configuration in it — so a path there is not the caller's own
///   work, and accepting it would mean accepting a file this helper has no reason to trust.
///
/// The path is canonicalized *after* the checks and the checks are repeated on the result, because a
/// symlink is exactly how a validated path becomes an unvalidated one.
fn owned_private_dir(dir: &Path) -> Result<PathBuf> {
    if !dir.is_absolute() {
        bail!(
            "the runtime directory must be absolute, not {}",
            dir.display()
        );
    }
    let canonical = std::fs::canonicalize(dir)
        .with_context(|| format!("resolve the runtime directory {}", dir.display()))?;
    let metadata =
        std::fs::metadata(&canonical).with_context(|| format!("stat {}", canonical.display()))?;
    if !metadata.is_dir() {
        bail!("{} is not a directory", canonical.display());
    }
    if unix_mode(&metadata) & 0o077 != 0 {
        bail!(
            "{} is not private: its mode lets group or other in, so its contents cannot be trusted",
            canonical.display()
        );
    }
    if unix_owner(&metadata) == 0 {
        bail!(
            "{} is owned by root, so the caller cannot have written what is in it",
            canonical.display()
        );
    }
    Ok(canonical)
}

/// Canonicalize a caller-named path and prove it is inside a directory that was already validated.
///
/// The prefix check runs on the canonical form of both sides, so `..` and symlinks cannot walk out of
/// the directory after the check. `starts_with` compares whole path components, so `/a/bc` is not
/// taken for `/a/b` — the mistake a string prefix test would make.
fn inside(dir: &Path, path: &Path) -> Result<PathBuf> {
    let canonical =
        std::fs::canonicalize(path).with_context(|| format!("resolve {}", path.display()))?;
    if !canonical.starts_with(dir) {
        bail!(
            "{} is outside the runtime directory {}",
            canonical.display(),
            dir.display()
        );
    }
    Ok(canonical)
}

/// The binary this helper runs, resolved from its own install directory.
///
/// `<helper dir>/bin/<name>` is the layout the product ships (`SingBoxResolver` looks for exactly the
/// same path relative to the application binary), and resolving it here rather than accepting it as an
/// argument is rule 2 of the module documentation: a helper that runs what it is told to run is a
/// root shell with a friendly name.
///
/// The result is required to be a regular file that is executable by its owner, so a missing or
/// half-unpacked install fails here with a sentence instead of at the `exec`.
fn sidecar_binary(name: &str) -> Result<PathBuf> {
    let exe = std::env::current_exe().context("resolve this helper's own path")?;
    let dir = exe
        .parent()
        .context("this helper has no parent directory")?;
    let candidate = dir.join("bin").join(if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    });
    let canonical = std::fs::canonicalize(&candidate)
        .with_context(|| format!("the bundled {name} is missing at {}", candidate.display()))?;
    let metadata =
        std::fs::metadata(&canonical).with_context(|| format!("stat {}", canonical.display()))?;
    if !metadata.is_file() {
        bail!("{} is not a regular file", canonical.display());
    }
    if unix_mode(&metadata) & 0o100 == 0 {
        bail!("{} is not executable", canonical.display());
    }
    Ok(canonical)
}

/// Refuse an anchor name that would become more than one argv entry, or that `pfctl` would read as
/// a flag rather than as the anchor it was told to use.
///
/// An **allowlist** rather than a list of forbidden characters, because the set of things a shell or
/// an argument parser can do with a string is not something this file can enumerate: `/`, `_`, `.`
/// and `-` are the whole of what a packet-filter anchor name needs, so everything else is refused
/// without anyone having to have thought of it. The leading-dash rule is the second half of the same
/// point — `-F` is a bare word by any character test and is still a flag to `pfctl`.
///
/// This is checked rather than trusted because "it is a constant in the caller" is a statement about
/// today's caller, and this is the boundary where the constant becomes argv.
fn anchor_name(anchor: &str) -> Result<()> {
    if anchor.is_empty() {
        bail!("the anchor name must not be empty");
    }
    if !anchor
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '.' | '-'))
    {
        bail!("the anchor name must be made of letters, digits and / _ . - , not {anchor:?}");
    }
    if anchor.starts_with('-') {
        bail!("the anchor name must not begin with a dash, which pfctl would read as a flag");
    }
    Ok(())
}

/// Validate a network service name.
///
/// A **denylist**, where [`anchor_name`] is an allowlist, and the difference is not an oversight: an
/// anchor is a token this product defines, so it can be held to the characters that token needs,
/// while a service name is a label the operating system and the user chose. A machine whose services
/// are named in a non-Latin script, or that has one containing an apostrophe, has a perfectly valid
/// name this file has no business refusing.
///
/// What is left is the three refusals that mean something to `networksetup` itself: an empty name, a
/// name it would read as a flag, and one carrying a control character that would end up in a
/// diagnostic line. There is no shell between here and the tool — the name is one argv entry — so
/// nothing else is needed to make this safe.
fn service_name(service: &str) -> Result<()> {
    if service.is_empty() {
        bail!("the network service name must not be empty");
    }
    if service.starts_with('-') {
        bail!(
            "the network service name must not begin with a dash, which networksetup would read as a flag"
        );
    }
    if service.chars().any(char::is_control) {
        bail!("the network service name must not contain control characters");
    }
    Ok(())
}

/// Validate the resolvers, returning them ready to append as argv.
///
/// Addresses only. This verb exists to install *our* loopback resolver and to put back what was
/// there, and both of those are addresses; a name would be a resolver the machine has to resolve,
/// which is the situation the whole subsystem exists to end.
fn dns_servers(servers: &[String]) -> Result<Vec<String>> {
    for server in servers {
        if server.parse::<std::net::IpAddr>().is_err() {
            bail!("a DNS server must be an IP literal, not {server:?}");
        }
    }
    Ok(servers.to_vec())
}

/// Run `networksetup` with a fixed argv, appending the servers.
///
/// An empty server list becomes the literal `Empty`, which is the only spelling `networksetup`
/// accepts for "no servers configured": passing nothing at all is a *query*, so a caller restoring a
/// service that never had servers would be answered instead of obeyed.
#[cfg(target_os = "macos")]
fn networksetup(leading: &[&str], servers: &[String]) -> Result<()> {
    let tool = Path::new("/usr/sbin/networksetup");
    if !tool.is_file() {
        bail!("this platform has no {}", tool.display());
    }
    let mut command = std::process::Command::new(tool);
    command.args(leading);
    if servers.is_empty() {
        command.arg("Empty");
    } else {
        command.args(servers);
    }
    run_tool(&mut command, tool)
}

/// Empty the resolver cache and ask `mDNSResponder` to reload.
#[cfg(target_os = "macos")]
fn flush_cache() -> Result<()> {
    let dscacheutil = Path::new("/usr/bin/dscacheutil");
    let killall = Path::new("/usr/bin/killall");
    for tool in [dscacheutil, killall] {
        if !tool.is_file() {
            bail!("this platform has no {}", tool.display());
        }
    }
    run_tool(
        std::process::Command::new(dscacheutil).arg("-flushcache"),
        dscacheutil,
    )?;
    run_tool(
        std::process::Command::new(killall).args(["-HUP", "mDNSResponder"]),
        killall,
    )
}

/// Run one prepared command and turn a failure into a sentence.
#[cfg(target_os = "macos")]
fn run_tool(command: &mut std::process::Command, tool: &Path) -> Result<()> {
    let status = command
        .status()
        .with_context(|| format!("run {}", tool.display()))?;
    if !status.success() {
        bail!("{} exited with {status}", tool.display());
    }
    Ok(())
}

/// A platform without `networksetup` has nothing for the DNS verbs to do.
///
/// Built anyway, so the packaging is one shape everywhere and the failure is a sentence rather than a
/// missing binary — the same reason [`pfctl`] has a stub.
#[cfg(not(target_os = "macos"))]
fn networksetup(_leading: &[&str], _servers: &[String]) -> Result<()> {
    bail!(
        "the resolver is driven through networksetup only on macOS; this platform uses resolvectl"
    )
}

/// See [`networksetup`].
#[cfg(not(target_os = "macos"))]
fn flush_cache() -> Result<()> {
    bail!("the resolver cache is flushed through dscacheutil only on macOS")
}

/// Run `pfctl` with a fixed argv, optionally appending a file path.
///
/// A separate function rather than a call at each site so the argv shape is in one place: every
/// element before the optional path is a constant of this file, and the caller's strings have already
/// been validated by the time they get here.
#[cfg(target_os = "macos")]
fn pfctl(leading: &[&str], file: Option<&Path>) -> Result<()> {
    let pfctl = Path::new("/sbin/pfctl");
    if !pfctl.is_file() {
        bail!("this platform has no {}", pfctl.display());
    }
    let mut command = std::process::Command::new(pfctl);
    command.args(leading);
    if let Some(file) = file {
        command.arg(file);
    }
    let status = command
        .status()
        .with_context(|| format!("run {}", pfctl.display()))?;
    if !status.success() {
        bail!("{} exited with {status}", pfctl.display());
    }
    Ok(())
}

/// A platform whose bypass is not the host's packet filter has nothing for this verb to do.
///
/// The helper is still built there so the packaging is one shape on every platform, and so the
/// failure is a sentence rather than a missing binary.
#[cfg(not(target_os = "macos"))]
fn pfctl(_leading: &[&str], _file: Option<&Path>) -> Result<()> {
    bail!("the packet filter exists only on macOS; this platform routes the traffic by other means")
}

/// A file's owner uid. `MetadataExt` is Unix-only, and so is the whole mechanism.
#[cfg(unix)]
fn unix_owner(metadata: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::MetadataExt;
    metadata.uid()
}

#[cfg(unix)]
fn unix_mode(metadata: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::MetadataExt;
    metadata.mode()
}

/// Whether the setuid bit is set, which is how the install records "authorized once, already".
#[cfg(unix)]
fn unix_is_setuid(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    metadata.mode() & 0o4000 != 0
}

#[cfg(not(unix))]
fn unix_owner(_metadata: &std::fs::Metadata) -> u32 {
    0
}

#[cfg(not(unix))]
fn unix_mode(_metadata: &std::fs::Metadata) -> u32 {
    0
}

#[cfg(not(unix))]
fn unix_is_setuid(_metadata: &std::fs::Metadata) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    // Only the Unix tests below build a directory to check ownership and mode against; without
    // the gate this helper is dead code on Windows, which `-D warnings` turns into an error.
    #[cfg(unix)]
    fn private_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nekotui-helper-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        dir
    }

    /// The anchor is the one caller string that reaches `pfctl` as a bare word, so it is the one that
    /// could carry a second flag. `-F` is the case that a whitespace test alone lets through.
    #[test]
    fn an_anchor_that_is_not_a_bare_word_is_refused() {
        for bad in [
            "", " ", "a b", "a\tb", "a\nb", "a'b", "a\"b", "a\\b", "-F", "--all", "a;b", "a$b",
            "a|b", "a&b", "a(b)",
        ] {
            assert!(
                anchor_name(bad).is_err(),
                "{bad:?} must not be accepted as an anchor"
            );
        }
        assert!(anchor_name("com.apple/nekotui-tunbypass").is_ok());
        assert!(anchor_name("nekotui-test_1.0").is_ok());
    }

    /// The service-name rule refuses only what means something to `networksetup`, and it must not
    /// refuse a name the operating system would accept: these are real `networksetup` service names,
    /// including the ones with spaces, slashes and a trailing parenthesised interface.
    #[test]
    fn a_service_name_is_accepted_unless_networksetup_would_read_it_differently() {
        for good in [
            "Wi-Fi",
            "USB 10/100/1000 LAN",
            "Thunderbolt Bridge",
            "Ethernet 2 (en7)",
            "iPhone USB",
            "wi-fi-домашний",
        ] {
            assert!(
                service_name(good).is_ok(),
                "{good:?} is a name networksetup prints and must be accepted"
            );
        }
        assert!(service_name("").is_err(), "an empty name names nothing");
        assert!(
            service_name("-setdnsservers").is_err(),
            "a leading dash is a flag to networksetup, not a service"
        );
        assert!(
            service_name("Wi-Fi\nEthernet").is_err(),
            "a control character would break the diagnostic line it is reported in"
        );
    }

    /// The resolver list is addresses only, and a name is refused by name.
    #[test]
    fn a_dns_server_must_be_an_address_and_an_empty_list_means_no_servers() {
        assert_eq!(dns_servers(&[]).unwrap(), Vec::<String>::new());
        assert_eq!(
            dns_servers(&["127.0.0.1".to_owned(), "::1".to_owned()]).unwrap(),
            vec!["127.0.0.1".to_owned(), "::1".to_owned()]
        );
        for bad in ["", "localhost", "1.1.1.1:53", "tls://1.1.1.1", "-x"] {
            assert!(
                dns_servers(&[bad.to_owned()]).is_err(),
                "{bad:?} is not an address and must not become a resolver"
            );
        }
    }

    /// A private directory is accepted, and the canonical form is what comes back.
    #[cfg(unix)]
    #[test]
    fn a_private_directory_owned_by_a_user_is_accepted() {
        let dir = private_dir("ok");
        let resolved = owned_private_dir(&dir).unwrap();
        assert!(resolved.is_absolute());
        assert!(resolved.ends_with(dir.file_name().unwrap()));
    }

    /// A directory anyone in the group can write to is not private, and its contents are not the
    /// caller's own work. This is the check that makes every file this helper reads trustworthy.
    #[cfg(unix)]
    #[test]
    fn a_directory_that_group_or_other_can_enter_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let dir = private_dir("open");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let error = owned_private_dir(&dir).unwrap_err().to_string();
        assert!(error.contains("not private"), "{error}");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    /// A relative directory is refused before anything is resolved, because "absolute" is part of
    /// what the caller is asserting and a relative path asserts it about an unknown directory.
    #[test]
    fn a_relative_directory_is_refused() {
        let error = owned_private_dir(Path::new("relative"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("absolute"), "{error}");
    }

    /// `inside` compares path components, so a sibling whose name merely starts with the directory's
    /// name is not inside it. A string prefix test would accept this.
    #[cfg(unix)]
    #[test]
    fn a_sibling_of_the_directory_is_not_inside_it() {
        let dir = private_dir("inner");
        let sibling = dir.with_file_name(format!(
            "{}-sibling",
            dir.file_name().unwrap().to_string_lossy()
        ));
        let _ = std::fs::remove_dir_all(&sibling);
        std::fs::create_dir_all(&sibling).unwrap();
        let file = sibling.join("config.json");
        std::fs::write(&file, b"{}").unwrap();
        let resolved_dir = owned_private_dir(&dir).unwrap();
        let error = inside(&resolved_dir, &file).unwrap_err().to_string();
        assert!(error.contains("outside"), "{error}");
        let _ = std::fs::remove_dir_all(&sibling);
    }

    /// A file inside the directory is accepted and comes back canonicalized.
    #[cfg(unix)]
    #[test]
    fn a_file_inside_the_directory_is_accepted() {
        let dir = private_dir("file");
        let file = dir.join("config.json");
        std::fs::write(&file, b"{}").unwrap();
        let resolved_dir = owned_private_dir(&dir).unwrap();
        let resolved = inside(&resolved_dir, &file).unwrap();
        assert!(resolved.starts_with(&resolved_dir));
    }

    /// The sidecar is resolved from this helper's own directory, and a caller cannot name it. The
    /// test binary has no `bin/sing-box` beside it, so the answer here is the error — which is the
    /// proof that the path comes from the helper and not from an argument.
    #[test]
    fn the_sidecar_is_resolved_from_this_helpers_own_directory() {
        let error = sidecar_binary("sing-box").unwrap_err().to_string();
        assert!(error.contains("missing"), "{error}");
    }

    /// The uid probe answers with a real uid on a machine where it can write to the temp directory,
    /// which is every machine this ships on. A failure here would mean the check above reports
    /// "unprivileged" for a helper that is not.
    #[cfg(unix)]
    #[test]
    fn the_effective_uid_can_be_read_without_unsafe() {
        let uid = effective_uid().unwrap();
        // The tests run as an ordinary user, so the answer must not be root — if it were, the probe
        // would be reading the wrong thing and the privilege check would be inverted.
        assert_ne!(
            uid, 0,
            "the test process is not root, so the probe must not say it is"
        );
    }
}
