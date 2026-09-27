//! `nekotui zapret …` — the raw tier from a shell (handbook §9, §14, §15).
//!
//! The TUI surface in §15 is a later slice, but everything it will do already has a shape, and a
//! developer who cannot drive that shape from a shell cannot test it on a real machine. This module
//! is that shell: the same [`neko_control::ZapretService`] calls a UI would make, with the output
//! printed as lines instead of drawn as a list.
//!
//! # Two kinds of command, two kinds of session
//!
//! * **Read-only** — `status`, `list`, `capture`, `test`. These build a
//!   [`ZapretService::read_only`] over the database alone. They take no owner lock and start no
//!   runtime, so they work while a TUI is running — which is the only moment a diagnostic is worth
//!   having.
//! * **Mutating** — `import`, `enable`, `stop`. These take the owner lock and spawn a runtime,
//!   because `enable` and `stop` reach the engine through
//!   [`neko_runtime::RuntimeHandle::zapret_apply`] and the coordinator is the only thing that can
//!   enforce handbook §1 п.11's exclusion against TUN. `import` needs none of that, but taking the
//!   lock for it too means one rule instead of two: a mutating command does not run beside another
//!   owner.
//!
//! # Why `enable` waits by default
//!
//! On macOS the engine is a system `LaunchDaemon` that outlives the command, so `enable` could
//! return immediately. On Linux the engine is a child of the process that started it, and a command
//! that returned would leave `nfqws` orphaned and its `nftables` rule installed with nothing left
//! able to remove it. Rather than have the same subcommand mean two different things per platform,
//! `enable` stays in the foreground until interrupted and takes the raw tier down on the way out;
//! `--no-wait` is the opt-out for the platform where the engine is a service, and it says so.

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use neko_control::{ZapretImportDefaults, ZapretImportRequest, ZapretService};
use neko_domain::{
    ErrorCode, InstanceId, RawEngineKind, RuntimeOwner, ZapretEngineSnapshot, ZapretEngineStatus,
    ZapretStrategySummary,
};
use neko_platform::{AppConfig, AppPaths, OwnerLock, owner_lock::OwnerKind};
use neko_runtime::{
    RuntimeManager, SingBoxResolver, XrayResolver, ZapretEngineResolver,
    zapret::tester::ZapretTestReport,
};
use neko_store::DbHandle;
use std::{
    io::Read,
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

/// The raw tier, from a shell.
#[derive(Debug, Subcommand)]
pub(crate) enum ZapretAction {
    /// Report the engine, the daemon, the catalog and the capture mechanism. Changes nothing and
    /// asks for no privilege.
    Status,
    /// Import a strategy: a `winws` `.bat` file, a directory of them, or a `zapret://` link. `-`
    /// reads standard input.
    Import {
        /// Path to a `.bat` file, a directory of them, or `-` for standard input.
        source: String,
        /// Override the strategy name derived from the file name. Refused for a directory, where
        /// there is no single strategy to name.
        #[arg(long)]
        name: Option<String>,
        /// Group to import into; created when missing. Defaults to `zapret`.
        #[arg(long)]
        group: Option<String>,
        /// Upstream tag to record in the provenance. Defaults to `user-supplied`, because a file
        /// the user provides makes no version claim.
        #[arg(long)]
        tag: Option<String>,
        /// Extra directory to search for the assets a `.bat` references. Repeatable, and searched
        /// after the `.bat`'s own directory and its `lists/`/`bin/` subdirectories.
        ///
        /// The committed fixture corpus needs this: `fixtures/zapret/bat/` holds the scripts and
        /// `fixtures/zapret/assets/` holds the payloads they reference, so importing offline means
        /// `--assets fixtures/zapret/assets`.
        #[arg(long = "assets", value_name = "DIR")]
        assets: Vec<PathBuf>,
    },
    /// List the zapret catalog: every group and its strategies.
    List,
    /// Compile a strategy and bring the raw tier up. Stays in the foreground until interrupted,
    /// unless `--no-wait` is given.
    Enable {
        /// Strategy id, unique id prefix, or exact name.
        strategy: String,
        /// Return as soon as the engine is up instead of waiting. Only meaningful where the engine
        /// outlives this process (macOS `zapretd`); on Linux it leaves an orphaned `nfqws`.
        #[arg(long)]
        no_wait: bool,
    },
    /// Take the raw tier down.
    Stop,
    /// Probe the endpoints a strategy exists to unblock. Rate-limited per §9.4 unless `--refresh`.
    Test {
        /// Strategy to test. Defaults to the active one.
        strategy: Option<String>,
        /// Ignore the 60-second rate-limit and probe again.
        #[arg(long)]
        refresh: bool,
    },
    /// Report how this platform captures traffic, and whether it is capturing now.
    Capture,
}

/// Run one `zapret` subcommand.
pub(crate) async fn run(
    paths: &AppPaths,
    cfg: AppConfig,
    root: PathBuf,
    action: ZapretAction,
) -> Result<()> {
    match action {
        ZapretAction::Status => status(paths, &root).await,
        ZapretAction::List => list(paths).await,
        ZapretAction::Capture => capture(paths).await,
        ZapretAction::Test { strategy, refresh } => test(paths, strategy, refresh).await,
        ZapretAction::Import {
            source,
            name,
            group,
            tag,
            assets,
        } => {
            import(
                paths,
                &cfg,
                &root,
                &source,
                ImportOptions {
                    name,
                    group,
                    tag,
                    assets,
                },
            )
            .await
        }
        ZapretAction::Enable { strategy, no_wait } => {
            enable(paths, &cfg, &root, &strategy, no_wait).await
        }
        ZapretAction::Stop => stop(paths, &cfg, &root).await,
    }
}

// =============================================================================================
// Read-only commands
// =============================================================================================

/// Open the database and a runtime-free service.
///
/// Not `async`: opening the database and building the service both hand back a handle immediately,
/// and the reads that do await are on the service, not here.
fn read_only(paths: &AppPaths) -> Result<ZapretService> {
    let db = DbHandle::open(paths.db_file()).map_err(anyhow::Error::msg)?;
    ZapretService::read_only(paths.clone(), db).map_err(anyhow::Error::msg)
}

async fn status(paths: &AppPaths, root: &Path) -> Result<()> {
    let resolver = ZapretEngineResolver {
        install_root: root.to_path_buf(),
        release_mode: false,
    };
    println!("zapret raw tier");
    println!("  engine directory: {}", root.join("bin").display());
    println!(
        "  this build runs:  {} (target {})",
        host_engine().display_name(),
        match host_engine() {
            RawEngineKind::Winws => "winws argv",
            RawEngineKind::Nfqws => "nfqws argv",
            RawEngineKind::Zapretd => "zapretd strategy document",
        }
    );
    for info in resolver.probe_all().await {
        let name = info.kind.display_name();
        if info.available {
            println!(
                "  {name:<8} available    {} ({})",
                info.path.display(),
                info.version
            );
        } else {
            println!("  {name:<8} unavailable  {}", info.path.display());
            if let Some(reason) = &info.unavailable_reason {
                println!("           reason: {reason}");
            }
        }
        if info.foreign_install_detected {
            println!(
                "           note: an upstream zapret-for-mac installation is present; it is left \
                 alone (§9.5)"
            );
        }
    }
    daemon_status();
    let service = read_only(paths)?;
    print_catalog(&service).await?;
    let snapshot = service
        .engine_snapshot()
        .await
        .map_err(anyhow::Error::msg)?;
    print_snapshot("engine", &snapshot);
    print_capture(&service.capture().await.map_err(anyhow::Error::msg)?);
    Ok(())
}

/// The macOS daemon's own state, or a note that this platform has no daemon.
fn daemon_status() {
    if !cfg!(target_os = "macos") {
        return;
    }
    let paths = match neko_platform::zapret_daemon::ZapretSystemPaths::resolve() {
        Ok(paths) => paths,
        Err(error) => {
            println!("  daemon   unavailable: {}", error.message);
            return;
        }
    };
    match neko_platform::zapret_daemon::status(&paths) {
        neko_platform::zapret_daemon::DaemonStatus::NotInstalled => {
            println!("  daemon   not installed (installed on the first enable)");
        }
        neko_platform::zapret_daemon::DaemonStatus::Installed { running } => {
            println!(
                "  daemon   installed, {}",
                if running {
                    "answering on the control socket"
                } else {
                    "not answering"
                }
            );
            println!("           socket: {}", paths.socket_path.display());
        }
    }
}

async fn list(paths: &AppPaths) -> Result<()> {
    let service = read_only(paths)?;
    print_catalog(&service).await
}

async fn capture(paths: &AppPaths) -> Result<()> {
    let service = read_only(paths)?;
    let report = service.capture().await.map_err(anyhow::Error::msg)?;
    print_capture(&report);
    Ok(())
}

/// Print the catalog, or the state a fresh install is in.
async fn print_catalog(service: &ZapretService) -> Result<()> {
    let catalog = service.catalog().await.map_err(anyhow::Error::msg)?;
    if catalog.is_empty() {
        println!("catalog  empty");
        println!(
            "         import one with `nekotui zapret import <file.bat>`; the committed corpus is \
             under fixtures/zapret/bat/"
        );
        return Ok(());
    }
    println!(
        "catalog  {} strateg{} in {} group{}",
        catalog.strategy_count(),
        if catalog.strategy_count() == 1 {
            "y"
        } else {
            "ies"
        },
        catalog.groups.len(),
        if catalog.groups.len() == 1 { "" } else { "s" }
    );
    for group in &catalog.groups {
        println!("  group {:<24} {}", group.name, group.id);
        for strategy in &group.strategies {
            print_strategy(strategy);
        }
    }
    Ok(())
}

/// One strategy line, in a fixed column layout so the output can be read and grepped.
fn print_strategy(strategy: &ZapretStrategySummary) {
    let marker = if strategy.active { "*" } else { " " };
    let outcome = strategy
        .last_test
        .map_or("untested", |outcome| outcome_name(outcome));
    println!(
        "  {marker} {:<32} {:<14} {:<10} {}",
        truncate(&strategy.name, 32),
        tier_name(strategy.tier),
        outcome,
        strategy.id
    );
}

/// Print the persisted engine snapshot.
fn print_snapshot(label: &str, snapshot: &ZapretEngineSnapshot) {
    let engine = snapshot.engine.map_or("none", |kind| kind.display_name());
    let strategy = snapshot
        .active_strategy_id
        .map_or_else(|| "none".to_owned(), |id| id.to_string());
    println!(
        "  {label:<8} {} (engine {engine}, pid {}, generation {}, strategy {strategy})",
        status_name(snapshot.status),
        snapshot
            .pid
            .map_or_else(|| "-".to_owned(), |pid| pid.to_string()),
        snapshot.generation,
    );
    if let Some(error) = &snapshot.last_error {
        println!("           last error: {error}");
    }
}

/// Print the capture mechanism.
fn print_capture(report: &neko_control::ZapretCaptureReport) {
    println!(
        "capture  {} — owned by {}; {}",
        report.mechanism,
        report.owned_by,
        if report.active { "ON" } else { "off" }
    );
    println!("         {}", report.detail);
    if !report.separate_switch {
        // Said out loud because a user who came looking for a toggle deserves to be told there is
        // none rather than to go hunting for the flag that would have been it.
        println!(
            "         there is no separate capture switch: enabling a strategy is enabling capture"
        );
    }
}

// =============================================================================================
// Mutating commands
// =============================================================================================

/// A runtime-owning session, held for the duration of one mutating command.
struct Session {
    _owner: OwnerLock,
    service: ZapretService,
}

/// Take the owner lock and spawn a runtime for a command that changes the raw tier.
///
/// Not `async` on purpose: every step is synchronous — the lock is a file, the resolvers shell out to
/// `version`, and spawning the runtime actor hands back a handle. Awaiting anything here would be a
/// hint that something long is happening, and nothing is.
fn session(paths: &AppPaths, cfg: &AppConfig, root: &Path) -> Result<Session> {
    let instance = InstanceId::new();
    let owner = OwnerLock::acquire(paths, OwnerKind::ZapretCli, instance).map_err(|error| {
        // Only one of the ways this can fail is "somebody else owns the runtime". A process probe
        // that could not run, or a lock file that could not be written, used to be reported as
        // another runtime holding the installation — which sends the user to look for a process
        // that does not exist and hides the real cause behind it.
        if error.code == ErrorCode::RuntimeOwnedElsewhere {
            anyhow::Error::msg(error).context(
                "another NekoTUI runtime owns this installation; stop it first, or run this \
                 command from that runtime's own UI",
            )
        } else {
            anyhow::Error::msg(error).context("could not take the runtime owner lock")
        }
    })?;
    let resolver = SingBoxResolver {
        install_root: root.to_path_buf(),
        release_mode: false,
    };
    let sing = resolver.resolve(cfg).map_err(anyhow::Error::msg).context(
        "the runtime needs the sing-box binary even for a zapret-only command, because it owns \
         every plane; run `just sing-box` or `just setup`",
    )?;
    let xray = XrayResolver {
        install_root: root.to_path_buf(),
        release_mode: false,
    }
    .resolve_optional(cfg)
    .unwrap_or(None);
    let runtime = RuntimeManager::spawn(
        paths.clone(),
        sing,
        xray,
        ZapretEngineResolver {
            install_root: root.to_path_buf(),
            release_mode: false,
        },
        RuntimeOwner::EmbeddedTui,
        instance,
        cfg.socks_port,
        cfg.controller_port,
        cfg.linux_tun_auto_redirect,
    );
    let db = DbHandle::open(paths.db_file()).map_err(anyhow::Error::msg)?;
    let service = ZapretService::new(paths.clone(), db, runtime).map_err(anyhow::Error::msg)?;
    Ok(Session {
        _owner: owner,
        service,
    })
}

/// What one `import` was asked for, gathered so the function that performs it stays readable.
struct ImportOptions {
    name: Option<String>,
    group: Option<String>,
    tag: Option<String>,
    assets: Vec<PathBuf>,
}

async fn import(
    paths: &AppPaths,
    cfg: &AppConfig,
    root: &Path,
    source: &str,
    options: ImportOptions,
) -> Result<()> {
    let ImportOptions {
        name,
        group,
        tag,
        assets,
    } = options;
    let session = session(paths, cfg, root)?;
    let mut service = session.service;
    if source == "-" {
        let mut buffer = String::new();
        std::io::stdin()
            .read_to_string(&mut buffer)
            .context("read the strategy from standard input")?;
        let mut request = ZapretImportRequest::from_text("stdin", buffer);
        request.name = name;
        request.group = group;
        request.upstream_tag = tag;
        request.extra_asset_dirs = assets;
        let outcome = service
            .import(&request)
            .await
            .map_err(anyhow::Error::msg)
            .context("convert and store the strategy")?;
        print_import(&outcome);
        return Ok(());
    }

    let path = PathBuf::from(source);
    if path.is_dir() {
        if name.is_some() {
            // Refused rather than ignored: silently dropping `--name` would import 22 strategies
            // under names the caller did not choose and never say so.
            bail!(
                "--name names one strategy, but {} holds many; import the file on its own to \
                 rename it",
                path.display()
            );
        }
        let defaults = ZapretImportDefaults {
            group,
            upstream_tag: tag,
            extra_asset_dirs: assets,
        };
        let batch = service
            .import_directory(&path, &defaults)
            .await
            .map_err(anyhow::Error::msg)
            .context("import the directory")?;
        print_batch(&batch);
        if !batch.failed.is_empty() {
            // A partial batch is a non-zero exit for the same reason a failed probe is: a script
            // that imports a folder and checks the status must not read a half-done job as done.
            std::process::exit(1);
        }
        return Ok(());
    }

    let text =
        std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    let mut request = ZapretImportRequest::from_path(&path, text);
    request.name = name;
    request.group = group;
    request.upstream_tag = tag;
    request.extra_asset_dirs = assets;
    let outcome = service
        .import(&request)
        .await
        .map_err(anyhow::Error::msg)
        .context("convert and store the strategy")?;
    print_import(&outcome);
    Ok(())
}

/// Print one imported strategy.
fn print_import(outcome: &neko_control::ZapretImportOutcome) {
    println!(
        "imported {} into group {:?}{}",
        outcome.name,
        outcome.group_name,
        if outcome.group_created {
            " (created)"
        } else {
            ""
        }
    );
    println!("  id        {}", outcome.id);
    println!("  tier      {}", tier_name(outcome.tier));
    println!("  platforms {}", platform_name(outcome.platforms));
    println!(
        "  assets    {}",
        if outcome.assets.is_empty() {
            "none referenced".to_owned()
        } else {
            outcome.assets.join(", ")
        }
    );
    for warning in &outcome.warnings {
        println!("  warning   {warning}");
    }
}

/// Print a directory import: what landed, and what did not.
fn print_batch(batch: &neko_control::ZapretBatchOutcome) {
    println!(
        "imported {} of {} file{} into group {:?}{}",
        batch.imported.len(),
        batch.total(),
        if batch.total() == 1 { "" } else { "s" },
        batch.group_name,
        if batch.group_created {
            " (created)"
        } else {
            ""
        }
    );
    for outcome in &batch.imported {
        println!(
            "  ok      {:<34} {:<14} {}",
            truncate(&outcome.source_file, 34),
            tier_name(outcome.tier),
            outcome.id
        );
    }
    for failure in &batch.failed {
        // The converter's own words, on one line, so a batch of 22 can be read at a glance and the
        // failures can be fed back one at a time.
        println!(
            "  failed  {:<34} {}",
            truncate(&failure.file, 34),
            failure.reason
        );
    }
}

async fn enable(
    paths: &AppPaths,
    cfg: &AppConfig,
    root: &Path,
    strategy: &str,
    no_wait: bool,
) -> Result<()> {
    let session = session(paths, cfg, root)?;
    let mut service = session.service;
    if cfg!(target_os = "macos") {
        println!(
            "enabling on macOS installs a system LaunchDaemon; expect one authorization prompt"
        );
    }
    let outcome = service
        .enable(strategy)
        .await
        .map_err(anyhow::Error::msg)
        .context("compile and activate the strategy")?;
    println!("enabled {:?}", outcome.strategy.name);
    println!("  strategy  {}", outcome.strategy.id);
    println!("  assets    {}", outcome.asset_count);
    print_snapshot("engine", &outcome.snapshot);
    for dropped in &outcome.dropped {
        // §25: a target that cannot express a field must say so rather than run something quietly
        // different from what the strategy says.
        println!("  dropped   {dropped}");
    }
    print_capture(&service.capture().await.map_err(anyhow::Error::msg)?);
    if no_wait {
        println!(
            "not waiting: the engine keeps running after this command exits. Stop it with \
             `nekotui zapret stop`."
        );
        return Ok(());
    }
    println!("press Ctrl-C to stop the raw tier");
    if tokio::signal::ctrl_c().await.is_ok() {
        let snapshot = service.disable().await.map_err(anyhow::Error::msg)?;
        print_snapshot("engine", &snapshot);
    }
    Ok(())
}

async fn stop(paths: &AppPaths, cfg: &AppConfig, root: &Path) -> Result<()> {
    let session = session(paths, cfg, root)?;
    let service = session.service;
    let snapshot = service.disable().await.map_err(anyhow::Error::msg)?;
    print_snapshot("engine", &snapshot);
    Ok(())
}

// =============================================================================================
// The tester
// =============================================================================================

async fn test(paths: &AppPaths, strategy: Option<String>, refresh: bool) -> Result<()> {
    // `test` records an outcome, so it writes — but it never touches the engine, so it needs no
    // runtime and no owner lock. Building the read-only service is what makes the tester usable
    // beside a running TUI, which is when a user actually reaches for it.
    let mut service = read_only(paths)?;
    let selector = match strategy {
        Some(selector) => selector,
        None => active_selector(&service).await?,
    };
    let cancellation = CancellationToken::new();
    let report = service
        .test(&selector, refresh, &cancellation)
        .await
        .map_err(anyhow::Error::msg)
        .context("probe the endpoints")?;
    print_report(&report);
    if report.outcome == neko_domain::TestOutcome::Unreachable
        || report.outcome == neko_domain::TestOutcome::Error
    {
        // A non-zero exit is what makes the tester usable in a loop over strategies, which is how
        // the upstream tool it mirrors is used.
        std::process::exit(1);
    }
    Ok(())
}

/// The active strategy's id, or the reason there is nothing to test.
async fn active_selector(service: &ZapretService) -> Result<String> {
    let active = service.active().await.map_err(anyhow::Error::msg)?;
    let active = active.ok_or_else(|| {
        anyhow::anyhow!(
            "no strategy is active; pass one explicitly, or run `nekotui zapret enable` first"
        )
    })?;
    Ok(active.id.to_string())
}

/// Print a test report.
fn print_report(report: &ZapretTestReport) {
    let outcome = outcome_name(report.outcome);
    if report.from_cache {
        println!(
            "test     {outcome} (cached; §9.4's rate-limit suppresses a second probe within 60s — \
             pass --refresh to probe again)"
        );
        return;
    }
    println!(
        "test     {outcome} — {}/{} endpoints answered, {} cut",
        report.answered(),
        report.probes.len(),
        report.cut()
    );
    for probe in &report.probes {
        let status = probe
            .status
            .map_or_else(|| "-".to_owned(), |status| status.to_string());
        println!(
            "  {:<8} {:<12} {:<24} {:<6} {:>6}ms {:>7}B  {}",
            probe.outcome.as_str(),
            probe.target.group,
            probe.target.key,
            status,
            probe.elapsed_ms,
            probe.bytes,
            probe.detail.as_deref().unwrap_or(""),
        );
    }
}

// =============================================================================================
// Formatting
// =============================================================================================

/// The name a [`neko_domain::TestOutcome`] is printed under.
fn outcome_name(outcome: neko_domain::TestOutcome) -> &'static str {
    match outcome {
        neko_domain::TestOutcome::Unknown => "unknown",
        neko_domain::TestOutcome::Testing => "testing",
        neko_domain::TestOutcome::Reachable => "reachable",
        neko_domain::TestOutcome::Unreachable => "unreachable",
        neko_domain::TestOutcome::Error => "error",
    }
}

/// The name a tier is printed under.
fn tier_name(tier: neko_domain::CapabilityTier) -> &'static str {
    match tier {
        neko_domain::CapabilityTier::ProxyOnly => "proxy-only",
        neko_domain::CapabilityTier::RawSupported => "raw-supported",
        neko_domain::CapabilityTier::RawRequired => "raw-required",
    }
}

/// The platforms a strategy claims, as a comma-separated list.
fn platform_name(platforms: neko_domain::PlatformMask) -> String {
    let mut names = Vec::new();
    for (bit, name) in [
        (neko_domain::PlatformMask::WINDOWS, "windows"),
        (neko_domain::PlatformMask::LINUX, "linux"),
        (neko_domain::PlatformMask::MACOS_DIVERT, "macos-divert"),
        (neko_domain::PlatformMask::MACOS_PROXY, "macos-proxy"),
    ] {
        if platforms.contains(bit) {
            names.push(name);
        }
    }
    if names.is_empty() {
        return "none".to_owned();
    }
    names.join(",")
}

/// The name an engine status is printed under.
fn status_name(status: ZapretEngineStatus) -> &'static str {
    match status {
        ZapretEngineStatus::Idle => "idle",
        ZapretEngineStatus::Starting => "starting",
        ZapretEngineStatus::Running => "running",
        ZapretEngineStatus::Stopping => "stopping",
        ZapretEngineStatus::Failed => "failed",
    }
}

/// Truncate `text` to `width` characters, marking the cut.
///
/// Counted in characters rather than bytes so a strategy named with a non-ASCII character does not
/// panic a column layout — the corpus is full of parentheses and dots, and a user's own file can be
/// named anything.
fn truncate(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_owned();
    }
    let kept: String = text.chars().take(width.saturating_sub(1)).collect();
    format!("{kept}…")
}

/// The engine kind this build runs, named for a caller that needs it without resolving it.
#[must_use]
pub(crate) const fn host_engine() -> RawEngineKind {
    neko_runtime::zapret::CompileTarget::host().engine()
}

#[cfg(test)]
mod tests {
    use super::*;
    use neko_runtime::zapret::tester::ProbeOutcome;

    /// Truncation is by characters and never panics, whatever the name.
    #[test]
    fn truncation_counts_characters() {
        assert_eq!(truncate("general", 32), "general");
        assert_eq!(truncate("general (ALT)", 8), "general…");
        // Multi-byte input must not split a character, which is what a byte slice would do.
        assert_eq!(truncate("общий (ALT)", 6), "общий…");
        assert_eq!(truncate("", 4), "");
    }

    /// Every platform name is reachable, and an empty mask says so rather than printing nothing.
    #[test]
    fn platform_names_cover_every_bit() {
        assert_eq!(
            platform_name(neko_domain::PlatformMask::ALL),
            "windows,linux,macos-divert,macos-proxy"
        );
        assert_eq!(platform_name(neko_domain::PlatformMask::NONE), "none");
        assert_eq!(platform_name(neko_domain::PlatformMask::LINUX), "linux");
    }

    /// The engine this build runs is the one the compile target feeds.
    #[test]
    fn the_host_engine_is_the_compile_targets_engine() {
        assert_eq!(
            host_engine(),
            neko_runtime::zapret::CompileTarget::host().engine()
        );
    }

    /// Probe outcomes have stable names, so the report can be grepped.
    #[test]
    fn probe_outcomes_are_named() {
        assert_eq!(ProbeOutcome::Answered.as_str(), "answered");
        assert_eq!(ProbeOutcome::Cut.as_str(), "cut");
        assert_eq!(ProbeOutcome::Failed.as_str(), "failed");
    }

    /// Every status and outcome has a printed name, so no branch of the report can fall through.
    #[test]
    fn statuses_and_outcomes_are_named() {
        for status in [
            ZapretEngineStatus::Idle,
            ZapretEngineStatus::Starting,
            ZapretEngineStatus::Running,
            ZapretEngineStatus::Stopping,
            ZapretEngineStatus::Failed,
        ] {
            assert!(!status_name(status).is_empty());
        }
        for outcome in [
            neko_domain::TestOutcome::Unknown,
            neko_domain::TestOutcome::Testing,
            neko_domain::TestOutcome::Reachable,
            neko_domain::TestOutcome::Unreachable,
            neko_domain::TestOutcome::Error,
        ] {
            assert!(!outcome_name(outcome).is_empty());
        }
    }
}
