//! `nekotui zapret …` — the raw tier from a shell (handbook §9, §14, §15).
//!
//! The TUI surface in §15 is a later slice, but everything it will do already has a shape, and a
//! developer who cannot drive that shape from a shell cannot test it on a real machine. This module
//! is that shell: the same [`neko_control::ZapretService`] calls a UI would make, with the output
//! printed as lines instead of drawn as a list.
//!
//! # Two kinds of command, two kinds of session
//!
//! * **Runtime-free** — `status`, `list`, `capture`, `test`, `import`. These build a
//!   [`ZapretService::read_only`] over the database alone. They take no owner lock and start no
//!   runtime, so they work while a TUI is running — which is the only moment a diagnostic is worth
//!   having — and they need no proxy binary. `test` and `import` write, but what they write is a row
//!   in the database and a file in the asset catalog, and neither is the engine.
//! * **Engine-owning** — `enable`, `stop`. These take the owner lock and spawn a runtime, because
//!   they reach the engine through [`neko_runtime::RuntimeHandle::zapret_apply`] and the coordinator
//!   is the only thing that can enforce handbook §1 п.11's exclusion against TUN.
//!
//! The lock guards the **engine**, not the database. That distinction is why `import` is in the first
//! group: taking the lock for it (as this module originally did) meant a machine with no proxy binary
//! could not import a strategy, because spawning the runtime requires sing-box — a dependency that
//! has nothing to do with converting a `.bat`.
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
use neko_control::{
    ZapretEnablePlacement, ZapretExitTarget, ZapretImportDefaults, ZapretImportRequest,
    ZapretPackPreview, ZapretService,
};
use neko_domain::{
    EngineFamily, ErrorCode, InstanceId, RawEngineKind, RuntimeOwner, ZapretEngineSnapshot,
    ZapretEngineStatus, ZapretStrategySummary,
};
use neko_platform::{AppConfig, AppPaths, OwnerLock, owner_lock::OwnerKind};
// The WARP engine's resolver, imported separately from the group below because an attribute on a
// nested `use`-tree item is not accepted by rustc — the whole statement has to carry the `cfg`
// (`ADR-0084`).
#[cfg(feature = "warp")]
use neko_runtime::warp::resolver::UsqueResolver;
use neko_runtime::{
    RuntimeManager, SingBoxResolver, XrayResolver, ZapretEngineResolver, ZapretPlacement,
    zapret::tester::{HttpsProbe, ZapretTestConfig, ZapretTestReport},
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
    /// Import a strategy: a `winws` `.bat` file, an `nfqws` `.txt` profile, a directory of either,
    /// or a `zapret://` link. `-` reads standard input.
    Import {
        /// Path to a `.bat` or `.txt` strategy file, a directory of them, or `-` for standard input.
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
        /// Supplier recorded in every display name (ADR-0086), e.g. `flowseal` or `zapretgui`.
        ///
        /// Defaults to `flowseal`, which is where the `.bat` corpus comes from. A profile corpus is
        /// a different supplier and has to say so: the name is not recoverable from the file, and
        /// `ZapretGUI` ships presets it wrote beside ones it republished from bol-van.
        #[arg(long)]
        supplier: Option<String>,
        /// Supplier for the files whose name starts with `PREFIX`, as `PREFIX=SUPPLIER`. Repeatable,
        /// first match winning, and only meaningful for a directory.
        ///
        /// A corpus can hold two authors in one flat folder: `ZapretGUI` ships its complete
        /// `winws1_builtin` corpus beside its republication of bol-van's presets, so importing it in
        /// one pass needs `--supplier-prefix original_bolvan=bolvan`. Without it the alternative is
        /// one `import` per file, which is 149 processes for one corpus.
        #[arg(long = "supplier-prefix", value_name = "PREFIX=SUPPLIER")]
        supplier_prefix: Vec<String>,
        /// Extra directory to search for the assets a `.bat` references. Repeatable, and searched
        /// after the `.bat`'s own directory and its `lists/`/`bin/` subdirectories.
        ///
        /// The committed fixture corpus needs this: `fixtures/zapret/bat/` holds the scripts and
        /// `fixtures/zapret/assets/` holds the payloads they reference, so importing offline means
        /// `--assets fixtures/zapret/assets`.
        #[arg(long = "assets", value_name = "DIR")]
        assets: Vec<PathBuf>,
        /// Import a strategy `packaging/zapret-pack/known-bad.toml` lists as measured-bad, instead of
        /// skipping it.
        ///
        /// Off by default, for the same reason the list exists: twenty-six rows of the shipped
        /// catalog were measured `unusable` or `harmful`, and a user reading them has no way to tell
        /// them from the ones nobody has tested yet. The flag is the re-check path — the filter must
        /// not become a dump from which nothing can be recovered.
        #[arg(long)]
        include_skipped: bool,
    },
    /// List the zapret catalog: every group and its strategies.
    List,
    /// Bring a strategy up as a **container exit** — the main path (ADR-0041).
    ///
    /// The strategy is compiled for the container's engine and started as its own container, whose
    /// netns is the scope, so this host needs no engine of its own. The exit outlives this command.
    ///
    /// When no container runtime can serve, this falls back to the **deprecated** per-platform engine
    /// (ADR-0044) so that the feature is not lost outright, and says so.
    Enable {
        /// Strategy id, unique id prefix, or exact name.
        strategy: String,
        /// Deprecated path only: leave the host engine running after this command exits instead of
        /// waiting. Only meaningful where the engine outlives this process (macOS `zapretd`); on
        /// Linux it leaves an orphaned `nfqws`. An exit always outlives this command.
        #[arg(long)]
        no_wait: bool,
    },
    /// Take the raw tier down **and remove the macOS daemon's launchd jobs**.
    ///
    /// Removing the job is what makes `stop` survive a reboot: the job's `RunAtLoad`/`KeepAlive`
    /// and its baked-in `--strategy` would otherwise bring the same datapath back. Safe when
    /// nothing was running.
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
    /// Write a strategy out as a **container exit**: the command line, the capture rule and the
    /// assets a container needs, so that `docker run` can start it.
    ///
    /// This is the host half of the container track (ADR-0041, handbook §5.2): the container runs
    /// `nfqws` inside its own netns and executes what the host compiled, and the only things that
    /// cross the boundary are this directory and the published loopback port. Nothing is started and
    /// no runtime is needed — the recipe is what runs the container.
    Export {
        /// Strategy id, unique id prefix, or exact name. Omitted with `--all`.
        strategy: Option<String>,
        /// Export every strategy in the catalog, one directory each, named after the strategy.
        #[arg(long)]
        all: bool,
        /// Directory to write into.
        ///
        /// Required rather than defaulted: the caller is a recipe that has to know the exact path it
        /// mounts, and a default under the application directory would be a second place the two
        /// could disagree about where the bundle is.
        #[arg(long, value_name = "DIR")]
        out: PathBuf,
    },
    /// Install a strategy **pack** into the `Zapret` group (handbook §10.5).
    ///
    /// A pack is the artifact `xtask zapret-pack` builds from a pinned upstream corpus, and installing
    /// it is idempotent: reconciling is by slug, so a second run of the same pack reports `0/0`. A
    /// strategy the pack no longer ships is marked `superseded` rather than deleted, and a strategy the
    /// user imported themselves is never touched — see §22.8.
    Pack {
        #[command(subcommand)]
        action: ZapretPackAction,
    },
    /// Run and stop **container exits**: which strategy runs, and on which port.
    ///
    /// The lifecycle is here rather than in a `just` recipe, and that is a decision rather than a
    /// preference. A recipe that starts a container has already chosen a strategy and a port, which
    /// makes the build tier the thing that manages traffic; the ecosystem tier builds the image and
    /// converts the corpus, and *this* chooses what runs where. The exit's published port is what
    /// nekotui's own server list then points at, so the AUX slot and the exit are one machine's
    /// decision from end to end.
    Exit {
        #[command(subcommand)]
        action: ZapretExitAction,
    },
}

/// What `nekotui zapret pack` can do.
#[derive(Debug, Subcommand)]
pub(crate) enum ZapretPackAction {
    /// Install a pack into the `Zapret` group.
    Install {
        /// Path to a pack (`pack-v1.jsonl.deflate`). Omitted, the **embedded** pack this binary was
        /// built with is installed (handbook §20.2/§20.3) — which is what a released binary does and
        /// what makes the command work with no network and no extra file.
        #[arg(long, value_name = "FILE")]
        file: Option<PathBuf>,
        /// Report what the pack holds without writing anything.
        #[arg(long)]
        dry_run: bool,
        /// Install a strategy `packaging/zapret-pack/known-bad.toml` lists as measured-bad, instead
        /// of skipping it.
        ///
        /// Off by default. The list is a seeding filter, not a corpus edit, so it has to be
        /// reversible without editing a committed file — that is what this flag is for.
        #[arg(long)]
        include_skipped: bool,
    },
}

/// What `nekotui zapret exit` can do.
#[derive(Debug, Subcommand)]
pub(crate) enum ZapretExitAction {
    /// Start an exit for a strategy, or re-point the existing one at it.
    ///
    /// Idempotent: an exit running this strategy keeps its port, so repeating `up` re-points rather
    /// than piling up containers. `--port` names one explicitly, for the case where a particular
    /// number is already in someone's configuration.
    Up {
        /// Strategy id, unique id prefix, or exact name.
        strategy: String,
        /// Publish on this loopback port instead of the first free one.
        #[arg(long)]
        port: Option<u16>,
    },
    /// Stop and remove exits. The capture rule lives in the container's netns, so it dies with the
    /// container and the host is left exactly as it was found.
    Down {
        /// The published port of the exit to remove. Omitted with `--all`.
        port: Option<u16>,
        /// Remove every exit this product started.
        #[arg(long)]
        all: bool,
    },
    /// Report the exits, the image and the container runtime. Changes nothing, and says what to
    /// install when there is no runtime rather than failing.
    Status,
}

/// Run one `zapret` subcommand.
pub(crate) async fn run(
    paths: &AppPaths,
    cfg: AppConfig,
    root: PathBuf,
    action: ZapretAction,
) -> Result<()> {
    match action {
        ZapretAction::Status => status(paths, cfg.socks_port, &root).await,
        ZapretAction::List => list(paths, cfg.socks_port).await,
        ZapretAction::Capture => capture(paths, cfg.socks_port).await,
        ZapretAction::Test { strategy, refresh } => {
            test(paths, cfg.socks_port, strategy, refresh).await
        }
        ZapretAction::Import {
            source,
            name,
            group,
            tag,
            supplier,
            supplier_prefix,
            assets,
            include_skipped,
        } => {
            import(
                paths,
                cfg.socks_port,
                &source,
                ImportOptions {
                    name,
                    group,
                    tag,
                    supplier,
                    supplier_prefix,
                    assets,
                    include_skipped,
                },
            )
            .await
        }
        ZapretAction::Enable { strategy, no_wait } => {
            enable(paths, &cfg, &root, &strategy, no_wait).await
        }
        ZapretAction::Stop => stop(paths, &cfg, &root).await,
        ZapretAction::Export { strategy, all, out } => {
            export(paths, cfg.socks_port, strategy, all, &out).await
        }
        ZapretAction::Pack { action } => pack(paths, cfg.socks_port, action).await,
        ZapretAction::Exit { action } => exit(paths, cfg.socks_port, action).await,
    }
}

/// Install a pack, or report what one holds without writing.
async fn pack(paths: &AppPaths, base_port: u16, action: ZapretPackAction) -> Result<()> {
    match action {
        ZapretPackAction::Install {
            file,
            dry_run,
            include_skipped,
        } => {
            let bytes = match &file {
                Some(file) => std::fs::read(file)
                    .map_err(|error| anyhow::anyhow!("cannot read {}: {error}", file.display()))?,
                // No `--file`: the pack this binary was built with, `include_bytes!`d at
                // `neko_control::EMBEDDED_PACK`.
                None => neko_control::EMBEDDED_PACK.to_vec(),
            };
            if dry_run {
                let pack = ZapretPackPreview::decode(&bytes).map_err(anyhow::Error::msg)?;
                println!(
                    "pack {} (format {}): {} strategies, {} assets, lua_compat {}",
                    pack.pack_id, pack.format, pack.strategies, pack.assets, pack.lua_compat
                );
                for (slug, sort, label) in &pack.entries {
                    println!("  {slug:<40} sort {sort:<6} {label}");
                }
                return Ok(());
            }
            let service = read_only(paths, base_port)?;
            let report = service
                .pack_install_filtered(&bytes, include_skipped)
                .await
                .map_err(anyhow::Error::msg)?;
            println!("{}", report.summary());
            if report.group_created {
                println!("group {:?} was created", report.group_name);
            }
            print_skips(&report.skipped);
            Ok(())
        }
    }
}

// =============================================================================================
// Read-only commands
// =============================================================================================

/// Open the database and a runtime-free service.
///
/// Not `async`: opening the database and building the service both hand back a handle immediately,
/// and the reads that do await are on the service, not here.
fn read_only(paths: &AppPaths, base_port: u16) -> Result<ZapretService> {
    let db = DbHandle::open(paths.db_file()).map_err(anyhow::Error::msg)?;
    ZapretService::read_only(
        paths.clone(),
        db,
        base_port,
        neko_runtime::zapret::runtime_from_env(),
    )
    .map_err(anyhow::Error::msg)
}

async fn status(paths: &AppPaths, base_port: u16, root: &Path) -> Result<()> {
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
    // The engine this build resolved, captured from the probe below so the daemon report can say
    // whether the *installed* job is running it.
    let mut resolved: Option<PathBuf> = None;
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
        if info.kind == host_engine() && info.available {
            resolved = Some(info.path.clone());
        }
    }
    placement_status(paths, resolved.as_deref());
    let service = read_only(paths, base_port)?;
    print_catalog(&service).await?;
    let snapshot = service
        .engine_snapshot()
        .await
        .map_err(anyhow::Error::msg)?;
    print_snapshot("engine", &snapshot);
    print_capture(&service.capture().await.map_err(anyhow::Error::msg)?);
    Ok(())
}

/// What owns the raw tier on this machine, and on which of the two placements.
///
/// This is the question `status` exists to answer after ADR-0033 split the lifecycle, because the two
/// placements have different owners and therefore different “what do I do about it” answers: an
/// embedded daemon belongs to a running TUI or CLI and dies with it, an installed service belongs to
/// launchd and outlives everything. Reporting only one of them would make the other invisible.
///
/// `resolved` is the engine this build resolved, when it resolved one, and it is what makes the
/// report answer the question a developer on this machine actually has: the service's locations are
/// **fixed system paths**, shared with a packaged installation, so the job on this machine may have
/// been installed by a different build. Saying which program the job runs is the difference between
/// "the daemon is installed" and "the daemon *I* installed is the one here".
fn placement_status(_paths: &AppPaths, _resolved: Option<&Path>) {
    // DEPRECATED (ADR-0044): the two host placements (`embedded`/`service`) were a fact about the
    // macOS `zapretd` daemon, which is off the tree's active path. What owns the raw tier now is the
    // container exit; the deprecated host engine, when it serves at all, is a child of the runtime
    // that started it — so there is one line to print and no socket to poll.
    println!(
        "  placement container exit (the raw tier runs as `nfqws` inside a Linux container; the \
         host engine is a deprecated fallback)"
    );
    /* the old daemon report, kept until the whole track is green without it:
    if !cfg!(target_os = "macos") {
        // Not a gap: the other platforms have no daemon to report on, and the line says why so the
        // absence reads as a design rather than as a missing feature.
        println!(
            "  placement embedded (this platform has no daemon; the engine is a child of the \
             runtime that started it)"
        );
        return;
    }
    let embedded_socket = paths.zapret_embed_socket();
    let embedded_live = neko_platform::zapret_daemon::socket_is_listening(&embedded_socket);
    let paths = match neko_platform::zapret_daemon::ZapretSystemPaths::resolve() {
        Ok(paths) => paths,
        Err(error) => {
            println!("  daemon   unavailable: {}", error.message);
            return;
        }
    };
    let service = neko_platform::zapret_daemon::status(&paths);
    println!("  placement {}", placement_label(service, embedded_live));
    if embedded_live {
        println!("            embedded socket: {}", embedded_socket.display());
    }
    match service {
        neko_platform::zapret_daemon::DaemonStatus::NotInstalled => {
            // Service placement only: an enable that stays embedded never installs this, and this
            // line used to claim the first enable did.
            println!(
                "  daemon   not installed (installed by \"Install service\", or by an enable that \
                 asks for the service)"
            );
            return;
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
    match neko_platform::zapret_daemon::installed_program(&paths) {
        Some(program) => {
            println!("           job runs: {}", program.display());
            match resolved {
                Some(ours) if same_program(&program, ours) => {
                    println!("           that is the engine this build resolved");
                }
                Some(ours) => {
                    // The state this line exists for. Two builds share one launchd label, so the job
                    // here can belong to whichever installed it last — and because launchd keeps the
                    // program it started, replacing the plist does not move the running daemon.
                    println!(
                        "           WARNING: this is NOT the engine this build resolved ({}); the \
                         job was installed by another build",
                        ours.display()
                    );
                    println!(
                        "           enabling from here rewrites the plist, but launchd keeps \
                         running the loaded job until it is booted out"
                    );
                }
                None => {
                    println!(
                        "           no engine resolved, so whether this is this build's is unknown"
                    );
                }
            }
        }
        // Not a failure: a plist that is absent, unreadable or not one of ours answers nothing, and
        // reporting that as a match would be the one wrong answer here.
        None => println!("           job runs: unknown (the plist carries no readable Program)"),
    }
    */
}

/* DEPRECATED (ADR-0044): both helpers below served only the daemon report above.
/// The placement that owns the raw tier right now, named for the report.
///
/// The service wins over the embedded socket when both look present: upstream takes an `flock` on the
/// instance lock, so at most one daemon is real, and a socket left behind by a `SIGKILL`ed embedded
/// child must not be reported as the live placement while an installed service is answering.
fn placement_label(
    service: neko_platform::zapret_daemon::DaemonStatus,
    embedded_live: bool,
) -> &'static str {
    match service {
        neko_platform::zapret_daemon::DaemonStatus::Installed { running: true } => {
            "service (the installed system daemon is answering)"
        }
        neko_platform::zapret_daemon::DaemonStatus::Installed { running: false }
            if embedded_live =>
        {
            "embedded (a running runtime owns it; the installed job is not answering)"
        }
        neko_platform::zapret_daemon::DaemonStatus::Installed { running: false } => {
            "service (installed, not answering)"
        }
        neko_platform::zapret_daemon::DaemonStatus::NotInstalled if embedded_live => {
            "embedded (a running runtime owns it; no service is installed)"
        }
        neko_platform::zapret_daemon::DaemonStatus::NotInstalled => {
            "none (no daemon installed and none embedded)"
        }
    }
}

/// Whether the installed job's program is the one this build resolved.
///
/// Compared after canonicalising, because the resolver canonicalises and the plist holds whatever
/// was resolved — so the two can spell one file differently and still be the same file. A pair that
/// cannot be canonicalised (a path that no longer exists) falls back to the literal comparison, and
/// is reported as a mismatch rather than as a match: "I could not confirm" and "it is not ours" both
/// mean the pin is unverified.
fn same_program(installed: &Path, resolved: &Path) -> bool {
    if installed == resolved {
        return true;
    }
    matches!(
        (installed.canonicalize(), resolved.canonicalize()),
        (Ok(left), Ok(right)) if left == right
    )
}
*/

async fn list(paths: &AppPaths, base_port: u16) -> Result<()> {
    let service = read_only(paths, base_port)?;
    print_catalog(&service).await
}

async fn capture(paths: &AppPaths, base_port: u16) -> Result<()> {
    let service = read_only(paths, base_port)?;
    let report = service.capture().await.map_err(anyhow::Error::msg)?;
    print_capture(&report);
    Ok(())
}

/// Write one strategy — or every strategy — out as a container exit.
///
/// Runtime-free on purpose, for the reason the module docs give for `import`: writing a directory is
/// not starting an engine, and requiring the proxy binaries to render a command line would make the
/// container path unavailable on a machine that has a container runtime and no sing-box of its own.
async fn export(
    paths: &AppPaths,
    base_port: u16,
    strategy: Option<String>,
    all: bool,
    out: &Path,
) -> Result<()> {
    let service = read_only(paths, base_port)?;
    match (strategy, all) {
        (Some(selector), false) => {
            let export = service
                .export_exit(&selector, out)
                .await
                .map_err(anyhow::Error::msg)?;
            print_export(&export);
            Ok(())
        }
        (None, true) => {
            let catalog = service.catalog().await.map_err(anyhow::Error::msg)?;
            let strategies = catalog.strategies();
            if strategies.is_empty() {
                bail!(
                    "the catalog is empty; import the corpus first \
                     (`nekotui zapret import fixtures/zapret/bat --assets fixtures/zapret/assets`)"
                );
            }
            let mut exported = 0_usize;
            for summary in &strategies {
                let dir = out.join(strategy_dir_name(&summary.name));
                match service.export_exit(&summary.id.to_string(), &dir).await {
                    Ok(export) => {
                        print_export(&export);
                        exported += 1;
                    }
                    // A strategy this target cannot express is reported and skipped rather than
                    // aborting the batch: the point of `--all` is "what can a container run", and one
                    // unsupported strategy would otherwise hide the other twenty.
                    Err(error) => println!(
                        "skipped  {} — {} ({:?})",
                        summary.name, error.message, error.code
                    ),
                }
            }
            println!(
                "exported {exported} of {} strateg{} into {}",
                strategies.len(),
                if strategies.len() == 1 { "y" } else { "ies" },
                out.display()
            );
            Ok(())
        }
        (Some(_), true) => bail!("pass either a strategy or --all, not both"),
        (None, false) => bail!("name a strategy, or pass --all to export the whole catalog"),
    }
}

/// Run one `nekotui zapret exit` subcommand.
///
/// Runtime-free, like `export` and for the same reason: starting a container does not start
/// nekotui's runtime, and taking the owner lock here would make an exit unavailable while a TUI was
/// open — which is the only moment anyone would want one.
async fn exit(paths: &AppPaths, base_port: u16, action: ZapretExitAction) -> Result<()> {
    let service = read_only(paths, base_port)?;
    match action {
        ZapretExitAction::Up { strategy, port } => {
            let exit = service
                .exit_up(&strategy, port)
                .await
                .map_err(anyhow::Error::msg)?;
            print_exit(&exit);
            Ok(())
        }
        ZapretExitAction::Down { port, all } => {
            let target = exit_down_target(port, all)?;
            let removed = service
                .exit_down(&target)
                .await
                .map_err(anyhow::Error::msg)?;
            if removed.is_empty() {
                println!("no exits to remove");
            } else {
                for name in &removed {
                    println!("removed  {name}");
                }
                println!(
                    "         the netns died with the container, so no rule and no process is left \
                     behind"
                );
            }
            Ok(())
        }
        ZapretExitAction::Status => {
            let status = service.exit_status().await.map_err(anyhow::Error::msg)?;
            print_exit_status(&status);
            Ok(())
        }
    }
}

/// Which exits `down` should remove, from the two flags.
///
/// Both ambiguous spellings have a plausible-looking wrong answer — `--all` with a port could ignore
/// either one — so they are refused rather than resolved. A removal that quietly does more than the
/// user asked is the one kind of mistake this subcommand must not make.
fn exit_down_target(port: Option<u16>, all: bool) -> Result<ZapretExitTarget> {
    match (port, all) {
        (Some(port), false) => Ok(ZapretExitTarget::Port { port }),
        (None, true) => Ok(ZapretExitTarget::All),
        (Some(_), true) => bail!("pass either a port or --all, not both"),
        (None, false) => bail!("name the exit's port, or pass --all"),
    }
}

/// One started exit, and the line that wires it into the runtime.
///
/// The instruction is printed rather than acted on because the two halves are separately visible
/// decisions: the exit is a SOCKS server on loopback, and making it AUX is the same `+` the user
/// presses for any other server. Saying so also names the one thing that surprises people — a lone
/// AUX connection is inert, because `compile_aux` returns `None` while there is no Primary.
fn print_exit(exit: &neko_control::ZapretExit) {
    println!(
        "exit     {:<32} queue {} · {} tokens · {} asset{}",
        truncate(&exit.strategy.name, 32),
        exit.queue,
        exit.tokens,
        exit.assets,
        if exit.assets == 1 { "" } else { "s" }
    );
    println!("         container {}", exit.container);
    println!("         bundle    {}", exit.bundle.display());
    for dropped in &exit.dropped {
        // The same §25 report `enable` prints: the container's engine may be running something
        // slightly different from what the strategy's text says, and that must be visible here too
        // rather than only on the path that happens to call `export`.
        println!("         dropped   {dropped}");
    }
    if !exit.logs.trim().is_empty() {
        for line in exit.logs.lines().filter(|line| !line.trim().is_empty()) {
            println!("         log  {line}");
        }
    }
    println!();
    println!(
        "use it:  add {} as a SOCKS5 server in nekotui, then press '+' to make it AUX",
        exit.endpoint()
    );
    println!(
        "         a zapret exit is AUX-only: Enter will refuse to make it Primary (Р10), and a \
         lone exit does nothing until some Primary exists"
    );
}

/// The exits, the image and the runtime — or the commands that install one.
fn print_exit_status(status: &neko_control::ZapretExitStatus) {
    match &status.runtime {
        Some(runtime) => {
            // The daemon is printed beside the CLI because "docker is installed" and "docker can
            // start a container" are different answers with different fixes, and this line is where
            // a user finds out which one they have.
            println!(
                "runtime  {runtime} · daemon {} · image {} ({})",
                if status.daemon {
                    "answering"
                } else {
                    "not answering"
                },
                status.image,
                if status.image_present {
                    "built"
                } else {
                    "not built"
                }
            );
            // Printed in the ready state too, where it is the sentence that says what to do next.
            // It comes from the status rather than from here so that the CLI, the TUI's raw-tier
            // screen and the error's detail cannot drift into three spellings of the same fix.
            for (index, line) in wrap(&status.advice(), ADVICE_WIDTH).iter().enumerate() {
                if index == 0 {
                    println!("advice   {line}");
                } else {
                    println!("         {line}");
                }
            }
        }
        None => {
            println!("runtime  none — this machine cannot start an exit yet");
            // The block rather than `advice()` here: it is the same fix with the two commands spelled
            // out, and printing both would say it twice.
            if let Some(guidance) = &status.guidance {
                for line in guidance.lines() {
                    println!("         {line}");
                }
            }
            return;
        }
    }
    if status.exits.is_empty() {
        println!("exits    none");
        return;
    }
    println!("exits");
    for row in &status.exits {
        let state = if row.running {
            "running"
        } else {
            "not running"
        };
        println!(
            "  {:<28} {:<20} {:<12} {}",
            truncate(&row.name, 28),
            row.strategy.as_deref().unwrap_or("?"),
            state,
            row.state
        );
        match row.host_port {
            Some(port) => println!("           endpoint 127.0.0.1:{port}"),
            None => println!("           no published port: this container is not one of ours"),
        }
    }
}

/// One exported exit, in the same column layout as the rest of the module's output.
fn print_export(export: &neko_control::ZapretExitExport) {
    println!(
        "exit     {:<32} queue {} · {} tokens · {} asset{}",
        truncate(&export.strategy.name, 32),
        export.queue,
        export.tokens,
        export.bundle.assets.len(),
        if export.bundle.assets.len() == 1 {
            ""
        } else {
            "s"
        }
    );
    println!("         {}", export.bundle.dir.display());
    match &export.bundle.rule {
        Some(path) => println!("         rule   {}", path.display()),
        // Said out loud rather than omitted: a strategy with no capture window produces an exit whose
        // engine holds a queue nothing feeds, and the recipe needs to be able to see that here rather
        // than infer it from "the container is up and nothing is desynchronised".
        None => println!(
            "         rule   none — this strategy declares no capture window, so the exit would \
             hold a queue nothing feeds"
        ),
    }
    for dropped in &export.dropped {
        println!("         dropped {dropped}");
    }
}

/// The directory one strategy's exit bundle goes into under `--all`.
///
/// Lower-case alphanumerics with single dashes, so `general (ALT9)` becomes `general-alt9` — the same
/// spelling the committed corpus uses for its fixtures, which makes a directory name in the state
/// directory recognisable to anyone who has looked at `fixtures/zapret/bat-parity/`. A name with
/// nothing usable in it falls back to a fixed word rather than to an empty component, which would
/// make the bundle land in the output root and overwrite the next strategy's.
fn strategy_dir_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut pending_dash = false;
    for character in name.chars() {
        if character.is_ascii_alphanumeric() {
            if pending_dash && !out.is_empty() {
                out.push('-');
            }
            pending_dash = false;
            out.push(character.to_ascii_lowercase());
        } else {
            pending_dash = true;
        }
    }
    if out.is_empty() {
        "strategy".to_owned()
    } else {
        out
    }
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
    // The engine breakdown, and it is a line rather than a column because a catalog is usually
    // single-engined: printing it always would put a `22 nfqws, 0 nfqws2` line under every list that
    // has nothing to say. When both are present it is the answer to "where are the zapret2
    // strategies" — the group holds them, and a list without this line cannot tell "missing" from
    // "present and indistinguishable".
    let zapret2 = catalog
        .groups
        .iter()
        .flat_map(|group| &group.strategies)
        .filter(|strategy| strategy.engine == EngineFamily::Nfqws2)
        .count();
    if zapret2 > 0 {
        println!(
            "         engines  {} nfqws (zapret 1) + {} nfqws2 (zapret2) — the pack half comes from \
             `zapret-ctr-pack-install`",
            catalog.strategy_count() - zapret2,
            zapret2
        );
    }
    for group in &catalog.groups {
        println!("  group {:<24} {}", group.name, group.id);
        for strategy in &group.strategies {
            print_strategy(strategy);
        }
    }
    print_duplicates(&catalog);
    Ok(())
}

/// Say so when the catalog holds a name twice.
///
/// A name is how a strategy is selected, so a duplicated one cannot be selected at all: `enable`
/// refuses it with `"x" names 2 strategies`, and without this line the user has no way to find out
/// why. The product does not create this state — storing a strategy replaces the group's row of the
/// same name — so it means either one name used in two groups, which is a legitimate catalog that
/// resolution nevertheless cannot address, or a catalog written before that rule existed.
fn print_duplicates(catalog: &neko_control::ZapretCatalog) {
    let duplicates = catalog.duplicated_names();
    if duplicates.is_empty() {
        return;
    }
    println!(
        "warning  {} name{} held by more than one strategy: {}",
        duplicates.len(),
        if duplicates.len() == 1 { "" } else { "s" },
        duplicates.join(", ")
    );
    println!("         a duplicated name cannot be used as a selector; pass an id instead");
}

/// One strategy line, in a fixed column layout so the output can be read and grepped.
fn print_strategy(strategy: &ZapretStrategySummary) {
    let marker = if strategy.active { "*" } else { " " };
    let outcome = strategy
        .last_test
        .map_or("untested", |outcome| outcome_name(outcome));
    // The `1`/`2` badge is the same one the TUI draws in the strategy cell (§14.3), for the same
    // reason: one group holds both engines, so a list that does not name the engine makes a zapret2
    // strategy and a zapret one look alike.
    println!(
        "  {marker} {} {:<31} {:<14} {:<10} {}",
        strategy.engine.badge(),
        truncate(&strategy.name, 31),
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
fn session(
    paths: &AppPaths,
    cfg: &AppConfig,
    root: &Path,
    placement: ZapretPlacement,
) -> Result<Session> {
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
    // This subcommand still owns every runtime plane, so the WARP path is resolved here too — it
    // feeds the TUN rule's `process_path` and nothing else in this command.
    //
    // Gated with the subsystem (`ADR-0084`), with the `spawn` argument below. The `zapret` command
    // never touches WARP itself; it resolves the path only because it happens to be the process that
    // owns the runtime.
    #[cfg(feature = "warp")]
    let usque = UsqueResolver {
        install_root: root.to_path_buf(),
        release_mode: false,
    }
    .resolve_optional(cfg)
    .unwrap_or(None);
    let runtime = RuntimeManager::spawn(
        paths.clone(),
        sing,
        xray,
        #[cfg(feature = "warp")]
        usque,
        ZapretEngineResolver {
            install_root: root.to_path_buf(),
            release_mode: false,
        },
        placement,
        RuntimeOwner::EmbeddedTui,
        instance,
        cfg.socks_port,
        cfg.controller_port,
        cfg.linux_tun_auto_redirect,
    );
    let db = DbHandle::open(paths.db_file()).map_err(anyhow::Error::msg)?;
    let service = ZapretService::new(
        paths.clone(),
        db,
        runtime,
        cfg.socks_port,
        neko_runtime::zapret::runtime_from_env(),
    )
    .map_err(anyhow::Error::msg)?;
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
    supplier: Option<String>,
    supplier_prefix: Vec<String>,
    assets: Vec<PathBuf>,
    /// Install a strategy `known-bad.toml` lists instead of skipping it.
    include_skipped: bool,
}

/// Refuse a supplier rule where there is only one strategy for it to select between.
///
/// `--supplier` already names that strategy's supplier, so a rule here could only be ignored; and an
/// ignored rule is a mislabelling nobody sees. `--name` is refused for a directory for the same
/// reason.
fn refuse_supplier_prefix_on_one_strategy(prefixes: &[String], what: &str) -> Result<()> {
    if prefixes.is_empty() {
        return Ok(());
    }
    bail!(
        "--supplier-prefix picks between the files of a directory, but {what} is one strategy; \
         pass --supplier instead"
    )
}

/// `PREFIX=SUPPLIER` as passed on the command line, split once at the first `=`.
///
/// Refused with the offending value named rather than skipped: a typo in a supplier rule would
/// otherwise silently leave the corpus labelled with the fallback supplier, which is exactly the
/// mislabelling `--supplier-prefix` exists to prevent.
fn parse_supplier_prefixes(values: &[String]) -> Result<Vec<(String, String)>> {
    values
        .iter()
        .map(|value| {
            value
                .split_once('=')
                .filter(|(prefix, supplier)| !prefix.is_empty() && !supplier.is_empty())
                .map(|(prefix, supplier)| (prefix.to_owned(), supplier.to_owned()))
                .with_context(|| {
                    format!("--supplier-prefix expects PREFIX=SUPPLIER, got {value:?}")
                })
        })
        .collect()
}

async fn import(
    paths: &AppPaths,
    base_port: u16,
    source: &str,
    options: ImportOptions,
) -> Result<()> {
    let ImportOptions {
        name,
        group,
        tag,
        supplier,
        supplier_prefix,
        assets,
        include_skipped,
    } = options;
    // No owner lock and no runtime, on purpose. Importing writes the database and the asset catalog
    // and never touches the engine, so it needs neither the lock — which exists to serialise *engine*
    // ownership, one raw tier per machine — nor sing-box, which the runtime needs only because it
    // owns every plane. Taking them anyway made `nekotui zapret import` refuse to import a strategy
    // on a machine without a proxy binary, which is both surprising and unnecessary; `test` already
    // writes without the lock for the same reason.
    let mut service = read_only(paths, base_port)?;
    if source == "-" {
        refuse_supplier_prefix_on_one_strategy(&supplier_prefix, "standard input")?;
        let mut buffer = String::new();
        std::io::stdin()
            .read_to_string(&mut buffer)
            .context("read the strategy from standard input")?;
        let mut request = ZapretImportRequest::from_text("stdin", buffer);
        request.name = name;
        request.group = group;
        request.upstream_tag = tag;
        request.source = supplier;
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
            source: supplier,
            source_prefixes: parse_supplier_prefixes(&supplier_prefix)?,
            include_skipped,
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

    refuse_supplier_prefix_on_one_strategy(&supplier_prefix, &path.display().to_string())?;
    let text =
        std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    let mut request = ZapretImportRequest::from_path(&path, text);
    request.name = name;
    request.group = group;
    request.upstream_tag = tag;
    request.source = supplier;
    request.extra_asset_dirs = assets;
    // The same filter the batch applies, applied to one file. Without this, a strategy the project
    // measured as harmful would be uninstallable by pointing at its directory and installable by
    // pointing at the file inside it — the filter would depend on how it was invoked.
    if let Some(skip) = neko_control::SeedFilter::embedded(include_skipped).check_request(&request)
    {
        print_skips(std::slice::from_ref(&skip));
        return Ok(());
    }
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
    // "updated" rather than "imported" when the group already held the name: the two are different
    // facts about the catalog, and a user who re-ran an import needs to know the row was rewritten
    // in place rather than added beside the old one.
    println!(
        "{} {} {} group {:?}{}",
        if outcome.replaced {
            "updated"
        } else {
            "imported"
        },
        outcome.name,
        if outcome.replaced { "in" } else { "into" },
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
    // `added` and `replaced` are separated because "imported 22 of 22" over a catalog that already
    // held the corpus reads like a doubling, and the whole reason a name is the identity here is
    // that a doubling makes every strategy unnameable.
    let mut summary = format!(
        "imported {} of {} file{} into group {:?}",
        batch.imported.len(),
        batch.total(),
        if batch.total() == 1 { "" } else { "s" },
        batch.group_name,
    );
    if batch.group_created {
        summary.push_str(" (created)");
    }
    if batch.replaced() > 0 {
        summary.push_str(&format!(
            " — {} added, {} updated in place",
            batch.added(),
            batch.replaced()
        ));
    }
    println!("{summary}");
    for outcome in &batch.imported {
        println!(
            "  {:<7} {:<34} {:<14} {}",
            if outcome.replaced { "upd" } else { "ok" },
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
    print_skips(&batch.skipped);
}

/// Print the strategies a seed left out, with the measurement that says why.
///
/// A skip is not a failure and does not change the exit code: the filter did its job. It is printed
/// because a catalog that is quietly smaller than the corpus is exactly the state this project keeps
/// being surprised by, and the reason is what turns "missing" into "measured".
fn print_skips(skipped: &[neko_control::ZapretSkip]) {
    if skipped.is_empty() {
        return;
    }
    println!(
        "  {} strateg{} not installed — `known-bad.toml` records a measurement:",
        skipped.len(),
        if skipped.len() == 1 { "y" } else { "ies" }
    );
    for skip in skipped {
        println!(
            "  skipped {:<34} {:<20} {}",
            truncate(&skip.name, 34),
            skip.verdict.as_str(),
            skip.reason
        );
        println!(
            "          {:<34} {} · re-check with --include-skipped",
            truncate(&skip.source_file, 34),
            skip.evidence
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
    // The runtime placement is a **deprecated-path** concern now: it decides whether the host engine
    // is a system service or this process's child. A container exit outlives this process either way,
    // so the flag changes nothing for the main path — which is why it is set before the call and only
    // reported when the fallback was actually taken.
    let placement = if no_wait {
        ZapretPlacement::Service
    } else {
        ZapretPlacement::Embed
    };
    let session = session(paths, cfg, root, placement)?;
    // Not `mut`: `enable` takes `&self`, because nothing on the activation path touches the §9.4
    // tester. `test` and `retest_after` still need `&mut`, which is why this is the only command
    // that does not ask for one.
    let service = session.service;
    let outcome = service
        .enable(strategy)
        .await
        .map_err(anyhow::Error::msg)
        .context("compile and activate the strategy")?;
    println!("enabled {:?}", outcome.strategy.name);
    println!("  strategy  {}", outcome.strategy.id);
    println!("  assets    {}", outcome.asset_count);
    println!("  placement {}", outcome.placement.summary());
    print_snapshot("engine", &outcome.snapshot);
    for dropped in &outcome.dropped {
        // §25: a target that cannot express a field must say so rather than run something quietly
        // different from what the strategy says.
        println!("  dropped   {dropped}");
    }

    // The main path, and it ends here: an exit is a container, so it outlives this command. Waiting
    // for Ctrl-C and tearing it down on the way out — what the host engine needs, because it is a
    // child of this process — would make a one-shot `enable` start and immediately stop the exit.
    if let ZapretEnablePlacement::Exit { endpoint, .. } = &outcome.placement {
        println!("  endpoint  {endpoint}");
        println!(
            "the exit runs in a container and outlives this command; point an AUX slot at the \
             endpoint above, and stop it with `nekotui zapret exit down --all`"
        );
        return Ok(());
    }

    // Everything below is the **deprecated** host-engine path (ADR-0044), reached only because no
    // container runtime could serve. It says so, because the two placements need different
    // follow-ups and a user who cannot tell them apart will maintain the wrong one.
    if let ZapretEnablePlacement::HostEngine { reason, .. } = &outcome.placement {
        println!(
            "note      the container exit could not serve, so this ran on the deprecated host engine"
        );
        println!("          reason: {reason}");
        println!("          run `just zapret-ctr-setup` to put the main path in place");
    }
    if cfg!(target_os = "macos") {
        println!(
            "enabling on macOS installs a system LaunchDaemon; expect one authorization prompt"
        );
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
    // The placement does not matter for a teardown: `teardown` stops the datapath and removes the
    // daemon job regardless of which one this session would have started.
    let session = session(paths, cfg, root, ZapretPlacement::Service)?;
    let service = session.service;
    // `teardown`, not `disable`: a fresh process has no in-memory engine slot, and the daemon may
    // still be steering from a previous session. `teardown` sends `stop` on the socket *and*
    // removes the launchd job, so this command genuinely leaves nothing behind.
    let snapshot = service.teardown().await.map_err(anyhow::Error::msg)?;
    print_snapshot("engine", &snapshot);
    Ok(())
}

// =============================================================================================
// The tester
// =============================================================================================

async fn test(
    paths: &AppPaths,
    base_port: u16,
    strategy: Option<String>,
    refresh: bool,
) -> Result<()> {
    // `test` records an outcome, so it writes — but it never touches the engine, so it needs no
    // runtime and no owner lock. Building the read-only service is what makes the tester usable
    // beside a running TUI, which is when a user actually reaches for it.
    let mut service = read_only(paths, base_port)?;
    let selector = match strategy {
        Some(selector) => selector,
        None => active_selector(&service).await?,
    };
    let cancellation = CancellationToken::new();
    // Read before `test`, because `test` takes the service mutably and the configuration is what
    // the report has to describe itself with.
    let config = service.test_config().clone();
    let report = service
        .test(&selector, refresh, &cancellation)
        .await
        .map_err(anyhow::Error::msg)
        .context("probe the endpoints")?;
    print_report(&report, &config);
    if report.outcome == neko_domain::TestOutcome::Unreachable
        || report.outcome == neko_domain::TestOutcome::Harmful
        || report.outcome == neko_domain::TestOutcome::Error
        || report.outcome == neko_domain::TestOutcome::Unusable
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
///
/// The `probes` line is not decoration. A verdict is only as good as the client that produced it —
/// the desync a strategy applies is tuned against a browser's handshake, and a client whose
/// `ClientHello` differs can be blocked where a browser is not — so the report says what it measured
/// with rather than leaving the user to infer that a `cut` on a host their browser reaches means the
/// strategy is broken. `ADR-0050` is that inference having been made for real, and the line naming
/// the client is what makes the next one detectable instead of mysterious.
fn print_report(report: &ZapretTestReport, config: &ZapretTestConfig) {
    let outcome = outcome_name(report.outcome);
    if report.from_cache {
        println!(
            "test     {outcome} (cached; §9.4's rate-limit suppresses a second probe within 60s — \
             pass --refresh to probe again)"
        );
        return;
    }
    // `Error` is "no endpoint answered **and** none was cut" — see `overall_outcome` — which is every
    // probe failing on the way out (DNS or connect). That is a statement about the machine, not about
    // the strategy, and `0/9 endpoints answered` would present it as the latter: the `9` claims nine
    // endpoints were exercised against the strategy, when in fact none of them was reached. The
    // counts are still printed, because they are what tells the reader which of the two happened.
    if report.outcome == neko_domain::TestOutcome::Error {
        println!(
            "test     {outcome} — no verdict: none of the {} probes reached an endpoint \
             (0 answered, 0 cut) — nothing here is a measurement of the strategy",
            report.probes.len()
        );
    } else if report.outcome == neko_domain::TestOutcome::Unusable {
        // Not "0/9": no probe was issued, so there is no denominator. A reader who saw numbers here
        // would read a blocked strategy, and the remedy for that is another strategy — while the
        // remedy for this one is nothing at all, because the strategy cannot be run in a container.
        println!(
            "test     {outcome} — the strategy could not be put in the path, so nothing was \
             measured; it will fail the same way until the strategy or this machine changes"
        );
        // The engine's own words, on their own line. They are the whole content of this verdict —
        // `could not mod tls` names a strategy that is incompatible with this build, while `could not
        // read bin/tls_clienthello_1.bin` names a defect in how the bundle was packed, and the remedy
        // differs — so a reader must be able to tell the two apart. The same text is now stored in
        // `zapret_strategies.test_reason`, which is what keeps it readable after the daemon's log has
        // rotated past it.
        if let Some(reason) = &report.reason {
            println!("why      {reason}");
        }
    } else if report.outcome == neko_domain::TestOutcome::Harmful {
        // The two halves of the claim, printed as the two measurements they are: what the strategy
        // did, and what the same endpoints did with nothing in the path. A reader who is going to
        // stop using a strategy on the strength of this line has to be able to see both — and the
        // `baseline` lines below are what make it checkable rather than asserted.
        println!(
            "test     {outcome} — none of the {} endpoints answered, and the control endpoints \
             answered on this machine's own path with no strategy in the way: this strategy is why \
             nothing works, not merely a strategy that unblocks nothing",
            report.probes.len()
        );
    } else {
        println!(
            "test     {outcome} — {}/{} endpoints answered, {} cut",
            report.answered(),
            report.probes.len(),
            report.cut()
        );
    }
    println!(
        "probes   {} endpoints, {} KiB ranged GET, {}s budget, up to {} at once, up to {} \
         attempt(s) each, {}",
        config.targets.len(),
        config.range_bytes / 1024,
        config.timeout.as_secs(),
        config.max_parallel,
        config.attempts_per_target.max(1),
        HttpsProbe::DESCRIPTION,
    );
    for probe in &report.probes {
        print_probe_line(probe);
    }
    // The second pass, when one was run — and it is run only on a full house, so its presence here
    // already says the h1 pass answered everything.
    //
    // Printed as one summary line plus the endpoints that did **not** answer, rather than as nine
    // more lines: the pass exists to catch a strategy that works for the probe and not for the
    // browser, and the whole finding is the endpoints it lost. A reader who sees `h2 9/9` learns that
    // the strategy is good under both versions; a reader who sees `h2 8/9` and one named endpoint
    // learns exactly what the browser will break on. The `x/y` above stays the h1 number on purpose —
    // see `ZapretTestReport::http2`.
    if !report.http2.is_empty() {
        let answered = report
            .http2
            .iter()
            .filter(|probe| probe.outcome == neko_runtime::zapret::tester::ProbeOutcome::Answered)
            .count();
        if answered == report.http2.len() {
            println!(
                "h2       {answered}/{} — the same endpoints answered over HTTP/2",
                report.http2.len()
            );
        } else {
            println!(
                "h2       {answered}/{} endpoints answered over HTTP/2 — the count above is the h1 \
                 one, and a browser speaks h2 to these hosts, so this is the number that describes \
                 what a user gets",
                report.http2.len()
            );
            for probe in report.http2.iter().filter(|probe| {
                probe.outcome != neko_runtime::zapret::tester::ProbeOutcome::Answered
            }) {
                print_probe_line(probe);
            }
        }
    }
    // The reference, when one was measured — which is exactly when the strategy's own probes answered
    // nothing. Printed after the strategy's lines and under a header that says what it is, because a
    // reader who took these for more strategy probes would read nine failures where the interesting
    // fact is the two endpoints that *worked* without the strategy.
    if !report.baseline.is_empty() {
        println!(
            "baseline {} control endpoints, probed on this machine's own path with no strategy in \
             the way — what the rows above are measured against",
            report.baseline.len()
        );
        for probe in &report.baseline {
            print_probe_line(probe);
        }
    }
    // The same two-state reading the TUI's badge shows, spelled out: a service is *whole* when every
    // one of its endpoints answered and *partly* when only some did, and a service in neither list
    // answered nothing at all. Printed as names rather than as the TUI's initials because this output
    // has a line to itself, and because a second copy of the initials rule here would be a second
    // source of truth for a question the degree already answers.
    //
    // It is worth the line because `x/y` alone cannot say *which* service is short: `8/9` with
    // YouTube half-answered and `8/9` with YouTube entirely cut are the same two numbers, and only
    // this distinguishes them.
    let degree = report.degree();
    if !degree.clear_groups.is_empty() || !degree.partial_groups.is_empty() {
        println!(
            "groups   whole: {} · partly: {}",
            group_names(&degree.clear_groups),
            group_names(&degree.partial_groups)
        );
    }
}

/// One endpoint's line, shared by the strategy's probes and the control baseline.
///
/// Shared rather than duplicated because the two lists are meant to be read *against* each other —
/// "the strategy timed out `google-web`, the baseline answered it in 240 ms" is one comparison, and
/// two formats would be two things for a reader to line up.
fn print_probe_line(probe: &neko_runtime::zapret::tester::TargetProbe) {
    let status = probe
        .status
        .map_or_else(|| "-".to_owned(), |status| status.to_string());
    // The attempt count is only worth a reader's attention when it is not one: "answered on
    // attempt 2" is a fact about the path that a single `answered` would hide, and a line that
    // said `attempt 1` on every healthy endpoint would be noise.
    let note = match (probe.attempts, probe.detail.as_deref()) {
        (1, Some(detail)) => detail.to_owned(),
        (1, None) => String::new(),
        (attempts, Some(detail)) => format!("attempt {attempts}: {detail}"),
        (attempts, None) => format!("attempt {attempts}"),
    };
    println!(
        "  {:<8} {:<12} {:<24} {:<6} {:>6}ms {:>7}B  {}",
        probe.outcome.as_str(),
        probe.target.group,
        probe.target.key,
        status,
        probe.elapsed_ms,
        probe.bytes,
        note,
    );
}

/// A group list as a comma-separated run, or `none` when it is empty.
///
/// `none` rather than an empty string because the two lists are printed on one line: a blank field
/// reads as a formatting bug, and "partly: " with nothing after it is exactly the ambiguity the word
/// removes.
fn group_names(groups: &[String]) -> String {
    if groups.is_empty() {
        "none".to_owned()
    } else {
        groups.join(", ")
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
        neko_domain::TestOutcome::Harmful => "harmful",
        neko_domain::TestOutcome::Error => "error",
        neko_domain::TestOutcome::Unusable => "unusable",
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
        // Printed as `armed` rather than as `running`: the tier is on and its placement was verified,
        // but no strategy is steering. `nekotui zapret status` is the surface a script reads, so the
        // word has to distinguish the two — a script that saw `running` would conclude a datapath was
        // up and could act on it.
        ZapretEngineStatus::Armed => "armed",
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

/// How wide the advice paragraph is wrapped.
///
/// Chosen so the widest label and the widest line together still fit an 80-column terminal: the
/// `advice   ` label is 9 columns, leaving 71. Advice is also the one message a user reads at the
/// moment the container tier has failed them, so it has to survive a split pane or a piped log.
const ADVICE_WIDTH: usize = 71;

/// Wrap `text` on whitespace to at most `width` characters per line.
///
/// Not [`truncate`]: advice names the fix, so cutting it short would leave the user with a command
/// they cannot read. Words longer than the width are emitted whole rather than split, because the
/// long tokens here are command names and a broken command is worse than a ragged margin.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let fits =
            !current.is_empty() && current.chars().count() + 1 + word.chars().count() <= width;
        if current.is_empty() || fits {
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(word);
        } else {
            lines.push(std::mem::take(&mut current));
            current.push_str(word);
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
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

    /// Wrapping keeps every word, and a command longer than the width survives whole.
    #[test]
    fn wrapping_never_loses_a_word() {
        assert_eq!(
            wrap("start it, then run setup", 40),
            ["start it, then run setup"]
        );
        assert_eq!(wrap("one two three four", 7), ["one two", "three", "four"]);
        // A token wider than the line is emitted whole: splitting `zapret-ctr-setup` would hand the
        // user a command that does not run.
        assert_eq!(
            wrap("run `just zapret-ctr-setup` now", 10),
            ["run `just", "zapret-ctr-setup`", "now"]
        );
        assert!(wrap("", 10).is_empty());
        // Every line is a re-joinable slice of the original, so no advice is silently dropped.
        let advice =
            "the docker daemon is not answering: start it, then run `just zapret-ctr-setup`";
        assert_eq!(wrap(advice, 30).join(" "), advice);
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

    /// An exit bundle's directory name is the corpus's spelling of the strategy, and never empty.
    ///
    /// The fallback is the load-bearing half: an empty component would make `--all` write every
    /// strategy into the output root and overwrite the previous one, which would look like `--all`
    /// silently exporting a single exit.
    #[test]
    fn strategy_directory_names_are_slugs() {
        assert_eq!(strategy_dir_name("general (ALT9)"), "general-alt9");
        assert_eq!(strategy_dir_name("general (ALT11)"), "general-alt11");
        assert_eq!(strategy_dir_name("  spaced  out  "), "spaced-out");
        assert_eq!(strategy_dir_name("ALT9"), "alt9");
        assert_eq!(strategy_dir_name("общий"), "strategy");
        assert_eq!(strategy_dir_name(""), "strategy");
        assert_eq!(strategy_dir_name("---"), "strategy");
    }

    /// Probe outcomes have stable names, so the report can be grepped.
    #[test]
    fn probe_outcomes_are_named() {
        assert_eq!(ProbeOutcome::Answered.as_str(), "answered");
        assert_eq!(ProbeOutcome::Cut.as_str(), "cut");
        assert_eq!(ProbeOutcome::Failed.as_str(), "failed");
    }

    /// `exit down` refuses the two shapes that would silently do the wrong thing.
    ///
    /// The mapping from flags to [`ZapretExitTarget`] is the whole of the subcommand's logic, and
    /// both ambiguous spellings have a plausible-looking wrong answer: `--all` with a port could
    /// either ignore the port or ignore the `--all`, and neither is what the user typed.
    #[test]
    fn exit_down_needs_exactly_one_way_to_name_what_it_removes() {
        assert_eq!(
            exit_down_target(Some(2081), false).expect("a port"),
            ZapretExitTarget::Port { port: 2081 }
        );
        assert_eq!(
            exit_down_target(None, true).expect("--all"),
            ZapretExitTarget::All
        );
        assert!(exit_down_target(Some(2081), true).is_err());
        assert!(exit_down_target(None, false).is_err());
    }

    /// Every status and outcome has a printed name, so no branch of the report can fall through.
    #[test]
    fn statuses_and_outcomes_are_named() {
        for status in [
            ZapretEngineStatus::Idle,
            ZapretEngineStatus::Armed,
            ZapretEngineStatus::Starting,
            ZapretEngineStatus::Running,
            ZapretEngineStatus::Stopping,
            ZapretEngineStatus::Failed,
        ] {
            assert!(!status_name(status).is_empty());
        }
        assert_eq!(status_name(ZapretEngineStatus::Armed), "armed");
        assert_ne!(
            status_name(ZapretEngineStatus::Armed),
            status_name(ZapretEngineStatus::Running),
            "a script reads this word to decide whether a datapath is up"
        );
        for outcome in [
            neko_domain::TestOutcome::Unknown,
            neko_domain::TestOutcome::Testing,
            neko_domain::TestOutcome::Reachable,
            neko_domain::TestOutcome::Unreachable,
            neko_domain::TestOutcome::Error,
            neko_domain::TestOutcome::Unusable,
        ] {
            assert!(!outcome_name(outcome).is_empty());
        }
    }

    /* DEPRECATED (ADR-0044): tests of the retired daemon placement report.
        /// The placement line distinguishes what `status` used to conflate.
        ///
        /// The states have to stay distinct because each sends the reader somewhere different: an
        /// answering service is launchd's, an embedded socket is a running TUI's, and "none" is the
        /// default state ADR-0033 makes peaceful.
        #[test]
        fn the_placement_line_names_the_owner() {
            use neko_platform::zapret_daemon::DaemonStatus;
            assert!(
                placement_label(DaemonStatus::Installed { running: true }, false)
                    .starts_with("service")
            );
            // Both present: the service is the one that is really steering, because the instance lock
            // allows only one daemon and a stale embedded socket outlives a `SIGKILL`ed child.
            assert!(
                placement_label(DaemonStatus::Installed { running: true }, true).starts_with("service")
            );
            assert!(
                placement_label(DaemonStatus::Installed { running: false }, true)
                    .starts_with("embedded")
            );
            assert!(
                placement_label(DaemonStatus::NotInstalled, true).starts_with("embedded"),
                "an embedded daemon with no service installed is the default state"
            );
            assert!(placement_label(DaemonStatus::NotInstalled, false).starts_with("none"));
            assert!(
                placement_label(DaemonStatus::Installed { running: false }, false)
                    .starts_with("service")
            );
        }

        /// The daemon report only claims the installed job is this build's when it can confirm it.
        ///
        /// The three answers must stay distinct, because they send the reader to three different places:
        /// same file, a *different* file (another build installed the job), and "I could not tell".
        #[test]
        fn the_installed_program_is_only_matched_when_it_is_the_same_file() {
            let ours = Path::new("/usr/local/libexec/nekotui-zapretd");
            assert!(same_program(ours, ours));
            assert!(
                !same_program(
                    Path::new("/Applications/NekoTUI.app/Contents/MacOS/zapretd"),
                    ours
                ),
                "a different path is a different build, not a match"
            );
            // Neither path exists here, so the literal comparison decides — and a pair that cannot be
            // canonicalised is reported as unverified rather than as ours.
            assert!(same_program(
                Path::new("/nonexistent/a/zapretd"),
                Path::new("/nonexistent/a/zapretd")
            ));
            assert!(!same_program(
                Path::new("/nonexistent/a/zapretd"),
                Path::new("/nonexistent/b/zapretd")
            ));
        }
    */
}
