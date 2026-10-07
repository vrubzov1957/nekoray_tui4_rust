//! The container runtime, as a **thin adapter over its own CLI** (handbook §4.3, §5.2, Р8).
//!
//! # What this module is, and the inversion it exists to fix
//!
//! A zapret exit is a container. Something has to start it, publish its port and remove it, and the
//! first version of this track put that something in `scripts/zapret-ctr.sh` — which meant the
//! *build* tier chose a strategy and a port, and nekotui only ever found out afterwards. That is the
//! inversion the user named: recipes must create the **ecosystem** (is the runtime installed, is the
//! image built, is the corpus converted) and the product must own the **traffic** (which exit, which
//! strategy, which port). This module is the product's half of that split.
//!
//! It is deliberately thin, because Р8 says there is no protocol between the host and the container:
//! every method here is one runtime subcommand and a parse of its output. There is no agent inside
//! the image, no socket, and nothing to speak to — which is also why nothing here needs to be
//! versioned against the image.
//!
//! # What it deliberately does not do
//!
//! * **It does not choose a strategy.** [`ExitRun::strategy`] is a parameter. A carrier that could
//!   pick one would be the script again, one layer down.
//! * **It does not choose a port.** [`ExitRun::host_port`] is a parameter, allocated by the caller
//!   with [`crate::ports::allocate_reserved`] so that the same collision-checked search the AUX
//!   slots use decides it, and the runtime's own ports are excluded.
//! * **It does not judge the carrier.** Whether the carrier forwards packets at L3 is the one thing
//!   that decides whether an exit can desynchronise anything at all
//!   (`zapret-container-carrier-verdict.md` §3), and answering it needs a probe rather than a
//!   version string. That verdict belongs to the ecosystem's doctor; this module assumes it was
//!   asked.
//!
//! # On Windows: a `dockerd` inside WSL2, not Docker Desktop
//!
//! `docker` on `PATH` is Docker Desktop on Windows, and Docker Desktop measures as a carrier that
//! **terminates the container's TCP in userspace** and reopens it from the host, so the desync
//! inside the container never reaches the wire (`zapret-container-carrier-verdict.md` §10). The
//! carrier that does forward is a `dockerd` running inside a WSL2 distribution, which is reachable
//! from Windows only through the `wsl` command — so on Windows [`Carrier::detect`] prefers a native
//! WSL2 daemon and spells every subcommand as `wsl -d <distro> -u root -- docker …`.
//!
//! One thing has to be translated with it: a bind mount's source. Docker Desktop shares `C:\…` with
//! its own engine, but a Linux `dockerd` receives the string verbatim, so `C:\Users\…` becomes a
//! directory that does not exist (and, being a bind mount, an *empty* one rather than an error).
//! [`Carrier::mount_path`] therefore rewrites a Windows drive path to the `/mnt/<drive>/…` spelling
//! the distribution sees before it reaches the command line.
//!
//! The distro is taken from `NEKOTUI_CTR_WSL_DISTRO` when the ecosystem tier set it, and otherwise
//! discovered by asking which running distribution has a `dockerd` that answers — which is what
//! makes `just run-package` (the product started without the script) work as well as
//! `just zapret-ctr-exit-up` (the script setting the variable).
//!
//! # The one check that is *not* delegated, because it fails silently
//!
//! A bind mount of a host path the carrier does not share yields an **empty directory**, not an
//! error. The exit then starts with no `argv.txt` and the failure surfaces as "the strategy is not
//! doing anything". [`Carrier::run`] therefore verifies the bundle is visible *inside* the container
//! before it reports success, and tears the container down if it is not — a check that costs one
//! `exec` and replaces a class of bug report that has no other symptom.

use crate::zapret::exit;
use neko_domain::{EngineFamily, ErrorCode, PublicError};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::process::Command;

/// The `--format` string [`Carrier::list`] asks the runtime for.
///
/// Tab-separated with no header, because it is parsed rather than read: [`exit::parse_records`]
/// splits on tabs and every field after the name is optional, which is what lets a container this
/// product did not start be *reported* rather than mistaken for an exit.
///
/// The label names are written out rather than interpolated, and
/// `the_listing_format_asks_for_the_labels_the_records_are_built_from` fails if one of them drifts
/// from [`exit::LABEL_STRATEGY`] and friends: a rename that reached the constants and not this string
/// would make every exit look label-less, which reads exactly like "no exits are running".
pub const LIST_FORMAT: &str = concat!(
    r#"{{.Names}}\t{{.Label "nekotui.zapret.port"}}"#,
    r#"\t{{.Label "nekotui.zapret.strategy"}}"#,
    r#"\t{{.Label "nekotui.zapret.queue"}}"#,
    r#"\t{{.Label "nekotui.zapret.lan"}}"#,
    // Before `.Status`, because [`exit::parse_records`] reads positionally and `.Status` is the one
    // field it takes as a trailing remainder: anything appended after it would be swallowed into the
    // status string rather than parsed.
    r#"\t{{.Label "nekotui.zapret.role"}}"#,
    // Beside the role and for the same reason: it is a label, so it has to sit before `.Status`.
    // Asked for even though a container started by an older build answers `<no value>`: the empty
    // column is what keeps that container from being *matched* as one of ours by strategy name
    // alone (`ADR-0086`).
    r#"\t{{.Label "nekotui.zapret.engine"}}"#,
    r#"\t{{.Status}}"#,
);

/// The filter [`Carrier::list`] uses: the marker label, not the name prefix.
///
/// A name is something a user can reproduce by hand, and a container called
/// `nekotui-zapret-exit-2081` that this product did not start must not be reported as an exit, let
/// alone removed by `exit down --all`. The label is set by [`ExitRun::labels`] and by nothing else.
pub const LIST_FILTER: &str = "label=nekotui.zapret.exit=1";

/// How long one runtime subcommand may take before it is reported as a timeout.
///
/// Generous for the ones that only talk to the daemon, and deliberately shorter than
/// [`RUN_TIMEOUT`]: a `docker ps` that takes thirty seconds is a wedged daemon, and waiting longer
/// only delays the message.
const CLI_TIMEOUT: Duration = Duration::from_secs(30);

/// How long `run` may take, including pulling nothing (the image is local by construction).
const RUN_TIMEOUT: Duration = Duration::from_secs(120);

/// How long [`Carrier::pull`] may take.
///
/// Far longer than every other budget here, and it has to be: this is the one command that talks to a
/// registry over the network rather than to the local daemon. A resolver image is tens of megabytes
/// and a slow link can legitimately spend minutes on it, so a timeout sized like the others would
/// report a working pull as a wedged daemon — the exact misdiagnosis the `m` window's damping exists
/// to avoid, one layer down.
const PULL_TIMEOUT: Duration = Duration::from_secs(600);

/// How long [`Carrier::run`] waits for the container to expose the mounted bundle.
///
/// The entrypoint installs the rule and starts two processes before it is idle, and `exec` works
/// from the moment the container's init is up — so this is short and polled rather than a single
/// sleep, because the common case is "immediately" and a fixed sleep would make every activation
/// pay for the slowest one.
const VISIBILITY_POLLS: u32 = 20;

/// The pause between visibility polls.
const VISIBILITY_INTERVAL: Duration = Duration::from_millis(200);

/// The ecosystem commands to run when no container runtime is available.
///
/// A constant rather than a message built at each site, because it is printed by the CLI, by the
/// TUI's exit screen and inside the error's `detail`, and three spellings of the same instruction is
/// how a user ends up running the wrong one.
pub const GUIDANCE: &str = "\
this machine has no container runtime for a zapret exit; the ecosystem tier installs one:
  just zapret-ctr-carrier    on Windows, start a native dockerd inside WSL2 (Docker Desktop cannot desync)
  just zapret-ctr-doctor     what this machine can do, and what to install if it cannot
  just zapret-ctr-setup      check the carrier, build the exit image, convert the strategy corpus
then nekotui owns the exits:  nekotui zapret exit up <strategy>";

/// The container runtime's CLI, resolved once per command.
///
/// Holds the **executable name** rather than a path: the OS resolves it against `PATH` on every
/// invocation, so a user who installs Docker after starting nekotui does not have to restart it.
///
/// `cli` is the **display** name — always `docker` for a runtime that runs over the Docker protocol,
/// including the WSL2 case — while `wsl` is what decides how a command is actually invoked. Keeping
/// the two apart is what lets `exit status` keep saying `docker` while the process it starts is
/// `wsl -d Ubuntu -u root -- docker …`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Carrier {
    cli: String,
    image: String,
    wsl: Option<WslCarrier>,
}

/// The WSL2 transport a carrier uses on Windows: which distribution hosts the `dockerd`, and which
/// socket in it to talk to.
///
/// A socket is carried because there are two places a native daemon can live: the distribution's own
/// default socket (if `docker.service` is running under systemd), or the one the ecosystem tier's
/// `zapret-ctr-carrier` starts at a path of its own when the default is not there. Empty means the
/// default; the field is a `String` rather than an enum because it is handed to `docker -H`
/// verbatim.
#[derive(Debug, Clone, PartialEq, Eq)]
struct WslCarrier {
    /// The distribution name, as `wsl -d` takes it.
    distro: String,
    /// The daemon's socket inside the distribution, or `None` for the default.
    docker_host: Option<String>,
}

/// What [`Carrier::run`] started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitStarted {
    /// The container's name.
    pub name: String,
    /// The runtime's log output so far, for a caller that shows why an exit is unhappy. Empty when
    /// the entrypoint has not printed anything yet, which is the normal case for a healthy start.
    pub logs: String,
}

/// One exit to start, with every choice already made by the caller.
#[derive(Debug, Clone)]
pub struct ExitRun<'a> {
    /// The container's name, from [`exit::container_name`].
    pub name: String,
    /// The loopback port the exit is published on: nekotui's choice, above every AUX listener.
    pub host_port: u16,
    /// The port the container listens on inside its netns, from [`exit::CONTAINER_SOCKS_PORT`].
    pub container_port: u16,
    /// The strategy the exit runs, from the catalog.
    ///
    /// Paired with [`Self::engine`] wherever a running exit is matched (`ADR-0086`): the two engines
    /// share strategy names by design, so the name alone names two containers.
    pub strategy: &'a str,
    /// The engine family the exit executes.
    ///
    /// An [`EngineFamily`] rather than a string, so the label's value is the one
    /// `EngineFamily::display_name` produces and the two cannot disagree — the label is matched
    /// against on the way back in, and a spelling that drifted here would read as "not our
    /// container".
    pub engine: EngineFamily,
    /// The queue the rule feeds and the engine binds.
    pub queue: u16,
    /// The bundle directory, mounted read-only at [`exit::MOUNT_DIR`].
    pub bundle_dir: &'a Path,
    /// The engine's working directory, mounted read-only at [`exit::ENGINE_CWD`].
    pub assets_dir: &'a Path,
    /// The resolver the container's own `/etc/resolv.conf` gets.
    ///
    /// A fallback rather than the exit's resolver — `sing-box` resolves through the DoT server in its
    /// own document — but it is passed explicitly so that the container never inherits whatever the
    /// carrier hands out, which on the measured network answered `NXDOMAIN` for the names an exit
    /// exists to unblock.
    pub resolver: &'a str,
    /// Whether to publish the port on the LAN (`0.0.0.0`) rather than on loopback.
    ///
    /// Off by default and off unless a caller asks, because the safe direction is the one that only
    /// this machine can reach. Turning it on is an explicit act the user performs (`shift+-`), and the
    /// label records it so `exit status` can report it back.
    pub share_lan: bool,
    /// Why this exit exists — a channel, or an instrument a measurement started.
    ///
    /// A field of the run rather than of the container, because only the caller knows: `exit up` is
    /// the user's channel and a test's route is the tester's instrument, and they are the same
    /// `docker run` otherwise. See [`exit::ZapretExitRole`].
    pub role: exit::ZapretExitRole,
}

impl ExitRun<'_> {
    /// The host address the port is published on: loopback, or every interface when LAN-shared.
    fn publish_host(&self) -> &'static str {
        if self.share_lan {
            "0.0.0.0"
        } else {
            "127.0.0.1"
        }
    }
}

impl ExitRun<'_> {
    /// The `--label` arguments, which are also how the exit is found again.
    fn labels(&self) -> Vec<String> {
        vec![
            format!("{}=1", exit::LABEL_MARK),
            format!("{}={}", exit::LABEL_STRATEGY, self.strategy),
            // The other half of the exit's identity. Written on every exit, including a probe's, so
            // that a lookup on `(strategy, engine)` finds exactly one container (`ADR-0086`).
            format!("{}={}", exit::LABEL_ENGINE, self.engine.display_name()),
            format!("{}={}", exit::LABEL_PORT, self.host_port),
            format!("{}={}", exit::LABEL_QUEUE, self.queue),
            // Written as `1`/`0` rather than only when on, so the fact is explicit on every exit and
            // a reader never has to infer "no label" as "loopback".
            format!("{}={}", exit::LABEL_LAN, u8::from(self.share_lan)),
            // Always written, including for a channel, so that "no label" stays a fact about an
            // older container rather than a value this build might mean anything by.
            format!("{}={}", exit::LABEL_ROLE, self.role.as_str()),
        ]
    }
}

/// The transport a published port speaks.
///
/// Spelled out rather than implied, because docker's `-p` defaults to TCP: `-p 127.0.0.1:53:53` and
/// `-p 127.0.0.1:53:53/udp` are two different mappings, and a resolver that has only the first is
/// unreachable for the UDP query every stub resolver sends first — a failure that looks like "the
/// resolver is down" rather than "the UDP half of the mapping was never written".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortProtocol {
    /// Stream transport, and docker's default.
    Tcp,
    /// Datagram transport, which a DNS listener needs as much as the stream one.
    Udp,
}

impl PortProtocol {
    /// The suffix docker's `-p` takes for this transport.
    ///
    /// Empty for [`Self::Tcp`] rather than `"/tcp"`, so a rendered mapping is byte-identical to what
    /// a user would type by hand — the tests compare against that spelling, and an explicit `/tcp`
    /// would make every assertion in this file read as if it were proving something it is not.
    #[must_use]
    pub const fn suffix(self) -> &'static str {
        match self {
            Self::Tcp => "",
            Self::Udp => "/udp",
        }
    }
}

/// One port mapping, with the host side and the container side named separately.
///
/// Separate ports rather than one, because they answer different questions: the container's port is
/// part of the image's contract with us, and the host's is ours to choose. [`ExitRun`] makes the same
/// split; this type is what lets a caller make it for a container that is not an exit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortPublish {
    /// The host address the port is published on.
    ///
    /// `127.0.0.1` for anything built by [`Self::loopback`]. A resolver published on `0.0.0.0` is an
    /// open resolver for the whole network, which is why the DNS subsystem refuses a wildcard rather
    /// than trusting the caller to remember — see [`Self::is_wildcard`].
    pub host_ip: String,
    /// The port on the host.
    pub host_port: u16,
    /// The port inside the container.
    pub container_port: u16,
    /// The transport.
    pub protocol: PortProtocol,
}

impl PortPublish {
    /// A mapping on loopback — the direction only this machine can reach.
    ///
    /// The constructor the DNS subsystem uses for the resolver's HTTP interface, and the default
    /// direction everywhere else in this module: sharing beyond the machine is an act a caller has to
    /// write out, not one it can arrive at by forgetting a field.
    #[must_use]
    pub fn loopback(host_port: u16, container_port: u16, protocol: PortProtocol) -> Self {
        Self::on_host("127.0.0.1", host_port, container_port, protocol)
    }

    /// A mapping on a named host address.
    ///
    /// The caller names the address, and this type never guesses one. It is a separate constructor
    /// rather than a field a caller may set so that "share this" is something written down: the DNS
    /// subsystem is the one caller that does, and it does it because the address it names is the
    /// container runtime's own and is reachable from nowhere else (ADR-0071).
    #[must_use]
    pub fn on_host(
        host_ip: &str,
        host_port: u16,
        container_port: u16,
        protocol: PortProtocol,
    ) -> Self {
        Self {
            host_ip: host_ip.to_owned(),
            host_port,
            container_port,
            protocol,
        }
    }

    /// Whether this mapping is confined to the loopback interface.
    ///
    /// Both families, because `::1` is as unreachable from the network as `127.0.0.1` and a check
    /// that only knew the `IPv4` spelling would report a correct v6-only mapping as exposed.
    #[must_use]
    pub fn is_loopback(&self) -> bool {
        self.host_ip == "127.0.0.1" || self.host_ip == "::1"
    }

    /// Whether this mapping is published on **every** address the machine has.
    ///
    /// The one state no caller may produce: a service on `0.0.0.0` (or `::`) is reachable from the
    /// local network, and for a resolver that is an open resolver. Compared as the string the field
    /// is, because docker's `-p` takes the address it was handed and no normalisation on our side
    /// would change what the daemon binds.
    #[must_use]
    pub fn is_wildcard(&self) -> bool {
        matches!(self.host_ip.as_str(), "0.0.0.0" | "::" | "[::]" | "")
    }

    /// The value docker's `-p` takes.
    #[must_use]
    pub fn render(&self) -> String {
        format!(
            "{}:{}:{}{}",
            self.host_ip,
            self.host_port,
            self.container_port,
            self.protocol.suffix()
        )
    }
}

/// A bind mount: a host path, the path it appears at inside the container, and whether the container
/// may write it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    /// The host path.
    ///
    /// Translated by [`Carrier::mount_path`] before it reaches the command line, which is what keeps
    /// a Windows drive path usable on the WSL2 carrier — a bind mount the daemon cannot resolve is
    /// an *empty directory* rather than an error, the silent failure this module's docs describe.
    pub source: PathBuf,
    /// The absolute path inside the container.
    pub target: String,
    /// Whether the container may write the mount.
    ///
    /// `false` is the safer direction and the one an exit takes for its bundle; a container that has
    /// to rewrite a config file it was given (the DNS resolver does) needs `true`, and it is written
    /// out here rather than assumed so that a read-only mount is never what a caller got by accident.
    pub read_only: bool,
}

/// What the runtime does when a container exits on its own.
///
/// An enum rather than a `&str`, because the choice that matters here is the *opposite* of the one an
/// exit makes, and a caller should have to write it down rather than pass a string that could be
/// spelled wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestartPolicy {
    /// Never restart — what an exit uses, and the runtime's own default.
    ///
    /// A crashed exit must be visible as crashed rather than silently resurrected, which is the
    /// complaint that opened the zapret track (handbook §5.4).
    No,
    /// Restart unless the user stopped it — what the DNS container uses.
    ///
    /// The two situations are genuinely different: a dead exit means one channel stopped steering,
    /// while a dead resolver means every name on the machine stops resolving. Visibility, which is
    /// what `No` buys an exit, comes to the resolver from the guard and the event stream instead.
    UnlessStopped,
}

impl RestartPolicy {
    /// The value docker's `--restart` takes.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::No => "no",
            Self::UnlessStopped => "unless-stopped",
        }
    }
}

/// What the runtime reports about a container's lifecycle.
///
/// Three values rather than a `bool`, because the caller's next move is different for each: a
/// `Stopped` container is started where it is, an `Absent` one has to be created, and a `Running` one
/// is left alone. Collapsing the first two into "not running" is what makes a guard recreate a
/// container it could have simply started — and recreate it with a fresh config, discarding whatever
/// the resolver had learned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerState {
    /// No container with this name.
    Absent,
    /// It exists and is not running.
    Stopped,
    /// It is running.
    Running,
}

impl ContainerState {
    /// Whether the container exists in any form.
    #[must_use]
    pub const fn exists(self) -> bool {
        !matches!(self, Self::Absent)
    }
}

/// One container to start, with every choice already made by the caller.
///
/// The generic counterpart of [`ExitRun`], and deliberately **not** a generalisation of it: an exit's
/// spec carries a strategy, a queue and a role because those are what make it an exit, and folding
/// them into `Option`s here would let an exit be started without them. This type exists for a
/// container that is *infrastructure* rather than a traffic channel — the DNS resolver — and it stays
/// thin because the carrier's job is to spell one `docker run`, not to model what is being run.
#[derive(Debug, Clone)]
pub struct ContainerRun<'a> {
    /// The container's name.
    pub name: String,
    /// The ports to publish. Empty means a container reachable only from its own netns.
    pub ports: Vec<PortPublish>,
    /// The `--label` pairs, which are also how the container is found again.
    pub labels: Vec<(String, String)>,
    /// The `--env` pairs.
    pub env: Vec<(String, String)>,
    /// The bind mounts.
    pub mounts: Vec<Mount>,
    /// The `--cap-add` names. Empty for a container that needs no capability at all.
    pub caps: Vec<String>,
    /// The restart policy, or `None` for the runtime's default.
    pub restart: Option<RestartPolicy>,
    /// The address the container's own `/etc/resolv.conf` gets, or `None` to let the runtime choose.
    ///
    /// `None` is the right value for a resolver container: it does not look names up itself (its
    /// upstreams are IP literals), and inheriting the host's resolver is precisely the leak a
    /// resolver container exists to close.
    pub resolver: Option<&'a str>,
    /// The command to run, appended after the image name. Empty means the image's own default.
    pub command: Vec<String>,
}

impl Carrier {
    /// Find a container runtime, or the refusal that names what to install.
    ///
    /// `NEKOTUI_CTR_RUNTIME` wins when it is set, because that is the name the ecosystem tier already
    /// uses and a machine with two runtimes has to be able to say which one an exit belongs to. It is
    /// taken as given rather than probed first: a user who named a runtime meant that runtime, and
    /// silently falling back to another would put an exit somewhere they are not looking.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::UnsupportedEnvironment`] when nothing answers `--version`, with [`GUIDANCE`] in
    /// the detail.
    pub async fn detect(image: impl Into<String>) -> Result<Self, PublicError> {
        let image = image.into();
        if let Some(explicit) = std::env::var_os("NEKOTUI_CTR_RUNTIME")
            .map(|value| value.to_string_lossy().into_owned())
            .filter(|value| !value.trim().is_empty())
        {
            let carrier = Self {
                cli: explicit,
                image,
                wsl: None,
            };
            return if carrier.answers().await {
                Ok(carrier)
            } else {
                Err(unavailable(&carrier.cli))
            };
        }
        // On Windows the carrier that can desynchronise is a `dockerd` inside WSL2, and `docker` on
        // `PATH` is Docker Desktop — which cannot. Try the native one first, then fall back to
        // whatever is on `PATH` so a machine without a WSL daemon keeps its previous behaviour.
        #[cfg(windows)]
        if let Some(wsl) = detect_wsl().await {
            let carrier = Self {
                cli: "docker".to_owned(),
                image: image.clone(),
                wsl: Some(wsl),
            };
            if carrier.answers().await {
                return Ok(carrier);
            }
        }
        for cli in ["docker", "podman"] {
            let carrier = Self {
                cli: cli.to_owned(),
                image: image.clone(),
                wsl: None,
            };
            if carrier.answers().await {
                return Ok(carrier);
            }
        }
        Err(unavailable("docker"))
    }

    /// The runtime CLI's name, for a caller that prints it.
    #[must_use]
    pub fn cli(&self) -> &str {
        &self.cli
    }

    /// The image an exit is started from.
    #[must_use]
    pub fn image(&self) -> &str {
        &self.image
    }

    /// Whether the CLI exists at all, which is a different question from whether its daemon answers.
    async fn answers(&self) -> bool {
        self.output(&["--version"]).await.is_ok()
    }

    /// Whether the daemon is reachable.
    ///
    /// Separate from [`Self::answers`] so that a machine with the CLI installed and the daemon
    /// stopped gets a message about the daemon. That is the state a fresh install is in, and telling
    /// a user to install Docker when they already have it is worse than saying nothing.
    #[must_use]
    pub async fn daemon_answers(&self) -> bool {
        self.output(&["info", "--format", "{{.ServerVersion}}"])
            .await
            .is_ok()
    }

    /// Whether the exit image is present locally.
    #[must_use]
    pub async fn image_present(&self) -> bool {
        self.output(&["image", "inspect", &self.image])
            .await
            .is_ok()
    }

    /// Fetch `self.image` without starting anything.
    ///
    /// A verb of its own rather than leaving the pull to [`Self::run_container`], and the difference is
    /// the whole point of the preparation tier: `docker run` pulls implicitly, so a "prepare the
    /// ecosystem" step built on `run` would leave a container **running** — the activation the
    /// preparation is defined as *not* doing. This asks the daemon for the image and stops there.
    ///
    /// The image is the pinned `name@sha256:…` reference, never a tag, so this is also where §D1's
    /// digest pin becomes true on a real machine rather than only in a constant.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::ExternalProcessFailed`] when the daemon refuses or cannot reach the registry, and
    /// [`ErrorCode::Timeout`] when it does not finish inside [`PULL_TIMEOUT`].
    pub async fn pull(&self) -> Result<(), PublicError> {
        let args = vec!["pull".to_owned(), self.image.clone()];
        self.output_owned(&args, PULL_TIMEOUT).await.map(|_| ())
    }

    /// Every exit this product started, running or not.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::ExternalProcessFailed`] when the daemon refuses, and [`ErrorCode::Timeout`] when
    /// it does not answer in time.
    pub async fn list(&self) -> Result<Vec<exit::ExitRecord>, PublicError> {
        let output = self
            .output(&["ps", "-a", "--filter", LIST_FILTER, "--format", LIST_FORMAT])
            .await?;
        Ok(exit::parse_records(&output))
    }

    /// Start an exit and confirm it can see what it was given.
    ///
    /// Idempotent by construction: an exit *is* "a container with this name", so a previous one is
    /// removed first. That is also how a strategy is changed on the same port, and it costs nothing
    /// on the host — the netns and the rule inside it die with the container (handbook §5.4).
    ///
    /// # Errors
    ///
    /// * [`ErrorCode::ExternalProcessFailed`] when the runtime refuses to start the container.
    /// * [`ErrorCode::UnsupportedEnvironment`] when the bundle is not visible inside the container,
    ///   which is the silent empty-mount failure the module docs describe. The container is removed
    ///   before the error is returned, so a failed activation does not leave an exit behind.
    /// * [`ErrorCode::Timeout`] when the runtime does not answer.
    pub async fn run(&self, spec: &ExitRun<'_>) -> Result<ExitStarted, PublicError> {
        // Best effort: "there was no previous container" and "the previous container is gone" are the
        // same state, and reporting the first as a failure would make the second activation on a port
        // refuse.
        let _ = self.output(&["rm", "-f", &spec.name]).await;

        let mut args = vec![
            "run".to_owned(),
            "-d".to_owned(),
            "--name".to_owned(),
            spec.name.clone(),
            // The two capabilities `nft -f` and a raw socket need. Nothing else is added: the exit
            // is a packet filter, not a privileged helper.
            "--cap-add".to_owned(),
            "NET_ADMIN".to_owned(),
            "--cap-add".to_owned(),
            "NET_RAW".to_owned(),
            "--dns".to_owned(),
            spec.resolver.to_owned(),
            // A bare `-p <p>:<p>` would publish on every interface *and* tie the exit's identity to
            // a number the image owns. The host is bound explicitly: loopback unless the user asked
            // for LAN sharing (`shift+-`), so the default is the direction only this machine can
            // reach. The two ports differ because the container listens on its own fixed port and the
            // host publishes it somewhere nekotui chose.
            "-p".to_owned(),
            format!(
                "{}:{}:{}",
                spec.publish_host(),
                spec.host_port,
                spec.container_port
            ),
            "-v".to_owned(),
            format!(
                "{}:{}:ro",
                self.mount_path(spec.bundle_dir),
                exit::MOUNT_DIR
            ),
            "-v".to_owned(),
            format!(
                "{}:{}:ro",
                self.mount_path(spec.assets_dir),
                exit::ENGINE_CWD
            ),
        ];
        for label in spec.labels() {
            args.push("--label".to_owned());
            args.push(label);
        }
        args.push(self.image.clone());

        // No `--restart`: a crashed exit must be visible as crashed rather than silently resurrected,
        // which is the complaint that opened this track (handbook §5.4).
        self.output_owned(&args, RUN_TIMEOUT).await?;

        if let Err(error) = self.confirm_visible(&spec.name).await {
            // The container is torn down before the error travels: leaving it would make the next
            // attempt on this port remove it anyway, and in between a user would see an exit in the
            // list that is not steering anything.
            let _ = self.output(&["rm", "-f", &spec.name]).await;
            return Err(error);
        }

        Ok(ExitStarted {
            name: spec.name.clone(),
            logs: self.logs(&spec.name).await.unwrap_or_default(),
        })
    }

    /// Start a container described by `spec`, without the assumptions [`Self::run`] makes for an exit.
    ///
    /// The differences are the whole reason there is a second entry point rather than a wider
    /// [`ExitRun`]:
    ///
    /// * **No `rm -f` first.** An exit *is* its name, so replacing a previous one is how a strategy
    ///   changes on a port; a container that is infrastructure is not, and deleting the previous one
    ///   unasked would turn "start it" into "restart it" without the caller having said so. A caller
    ///   that wants replacement calls [`Self::remove`] first.
    /// * **No capabilities of its own.** [`Self::run`] adds `NET_ADMIN`/`NET_RAW` because a packet
    ///   filter needs them; this adds only what `spec.caps` names, so a container that needs none
    ///   gets none — granting a capability "just in case" is how a bonus subsystem becomes a
    ///   privileged one.
    /// * **No visibility check.** [`Self::run`] confirms the strategy bundle is readable inside the
    ///   container because an invisible bundle is a silent empty mount. A caller here is expected to
    ///   ask the container itself whether it is healthy — the DNS engine polls the resolver's own
    ///   HTTP endpoint — which is the same check made against the thing that would actually fail,
    ///   rather than against a proxy for it.
    ///
    /// The container id `docker run -d` prints is returned, trimmed: it is what a diagnostic shows
    /// when a container started but is not behaving.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::ExternalProcessFailed`] when the runtime refuses to start the container, and
    /// [`ErrorCode::Timeout`] when it does not answer.
    pub async fn run_container(&self, spec: &ContainerRun<'_>) -> Result<String, PublicError> {
        let args = self.container_argv(spec);
        Ok(self
            .output_owned(&args, RUN_TIMEOUT)
            .await?
            .trim()
            .to_owned())
    }

    /// The arguments one `docker run` for `spec` becomes.
    ///
    /// A pure function of the spec and the carrier, and separate from [`Self::run_container`] for the
    /// reason every renderer in this workspace is separate from its effect: the mapping from a
    /// description to a command line is the part that can be wrong in a way nobody notices, and it is
    /// the part a test can check without a container runtime.
    fn container_argv(&self, spec: &ContainerRun<'_>) -> Vec<String> {
        let mut args = vec![
            "run".to_owned(),
            "-d".to_owned(),
            "--name".to_owned(),
            spec.name.clone(),
        ];
        for port in &spec.ports {
            args.push("-p".to_owned());
            args.push(port.render());
        }
        for (key, value) in &spec.labels {
            args.push("--label".to_owned());
            args.push(format!("{key}={value}"));
        }
        for (key, value) in &spec.env {
            args.push("--env".to_owned());
            args.push(format!("{key}={value}"));
        }
        for mount in &spec.mounts {
            args.push("-v".to_owned());
            args.push(format!(
                "{}:{}{}",
                self.mount_path(&mount.source),
                mount.target,
                if mount.read_only { ":ro" } else { "" }
            ));
        }
        for cap in &spec.caps {
            args.push("--cap-add".to_owned());
            args.push(cap.clone());
        }
        if let Some(policy) = spec.restart {
            args.push("--restart".to_owned());
            args.push(policy.as_str().to_owned());
        }
        if let Some(resolver) = spec.resolver {
            args.push("--dns".to_owned());
            args.push(resolver.to_owned());
        }
        args.push(self.image.clone());
        args.extend(spec.command.iter().cloned());
        args
    }

    /// Start an existing container that is not running.
    ///
    /// The one operation a guard needs and an exit never does: an exit is removed and recreated when
    /// its strategy changes, while a resolver container that the runtime stopped — because the daemon
    /// restarted, or the machine woke — is the same container with the same published port, and
    /// starting it is cheaper and less disruptive than replacing it.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::ExternalProcessFailed`] when there is no such container or the runtime refuses.
    pub async fn start(&self, name: &str) -> Result<(), PublicError> {
        self.output(&["start", name]).await.map(|_| ())
    }

    /// What the runtime says about the container's lifecycle.
    ///
    /// One `inspect` rather than an existence test plus a running test, because the caller's next move
    /// depends on all three answers and asking twice can see two different states: a container that
    /// was stopped between the calls would be reported as absent and started a second time.
    ///
    /// [`ContainerState::Absent`] is also what a **daemon that is not answering** produces, because
    /// `docker inspect` fails the same way for both and the runtime's error text is not a contract.
    /// A caller that has to tell them apart asks [`Self::daemon_answers`] first — the same split
    /// [`Self::image_present`] already relies on.
    #[must_use]
    pub async fn state(&self, name: &str) -> ContainerState {
        match self
            .output(&["inspect", "--format", "{{.State.Status}}", name])
            .await
        {
            Ok(out) if out.trim() == "running" => ContainerState::Running,
            Ok(_) => ContainerState::Stopped,
            Err(_) => ContainerState::Absent,
        }
    }

    /// Stop and remove an exit.
    ///
    /// Removal rather than `stop`, because a stopped exit is a container that still owns its name and
    /// its published port, and the next activation on that port would have to remove it anyway.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::ExternalProcessFailed`] when the runtime refuses. A missing container is not a
    /// refusal: `rm -f` is idempotent and reports success.
    pub async fn remove(&self, name: &str) -> Result<(), PublicError> {
        self.output(&["rm", "-f", name]).await.map(|_| ())
    }

    /// The container's log output, for a caller that shows why an exit is unhappy.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::ExternalProcessFailed`] when the container does not exist.
    pub async fn logs(&self, name: &str) -> Result<String, PublicError> {
        self.output(&["logs", "--tail", "40", name]).await
    }

    /// The program and arguments a subcommand becomes on this carrier.
    ///
    /// For a WSL2 carrier this is the one place the `wsl -d <distro> -u root -- docker …` spelling is
    /// written: `-u root` because the daemon's socket is owned by root inside the distribution and the
    /// product runs as the Windows user, and `-H` only when the daemon is at the socket the ecosystem
    /// tier started rather than the distribution's own. For every other carrier it is the CLI and the
    /// arguments unchanged.
    fn invocation(&self, args: &[String]) -> (String, Vec<String>) {
        match &self.wsl {
            None => (self.cli.clone(), args.to_vec()),
            Some(wsl) => {
                let mut argv = vec![
                    "-d".to_owned(),
                    wsl.distro.clone(),
                    "-u".to_owned(),
                    "root".to_owned(),
                    "--".to_owned(),
                    "docker".to_owned(),
                ];
                if let Some(host) = &wsl.docker_host {
                    argv.push("-H".to_owned());
                    argv.push(host.clone());
                }
                argv.extend(args.iter().cloned());
                ("wsl".to_owned(), argv)
            }
        }
    }

    /// A host path as the carrier must see it.
    ///
    /// Unchanged except on a WSL2 carrier, where a Windows drive path has to become `/mnt/<drive>/…`:
    /// a Linux `dockerd` cannot interpret `C:\…`, and a bind mount it cannot resolve yields an empty
    /// directory rather than an error — the silent failure this module's docs name.
    fn mount_path(&self, path: &Path) -> String {
        if self.wsl.is_some() {
            wsl_mount_path(path)
        } else {
            path.display().to_string()
        }
    }

    /// Whether the bundle the exit was given is actually visible inside it.
    ///
    /// The check is one `exec` against the file the entrypoint itself reads first, so a success here
    /// means the two mounts resolved *and* the entrypoint will find its command line. Polled rather
    /// than slept on: a container that has just been created is not always ready for `exec`, and the
    /// common case is ready immediately.
    async fn confirm_visible(&self, name: &str) -> Result<(), PublicError> {
        let probe = format!("{}/{}", exit::MOUNT_DIR, exit::ARGV_FILE);
        for _ in 0..VISIBILITY_POLLS {
            if self
                .output(&["exec", name, "test", "-f", &probe])
                .await
                .is_ok()
            {
                return Ok(());
            }
            tokio::time::sleep(VISIBILITY_INTERVAL).await;
        }
        Err(PublicError::new(
            ErrorCode::UnsupportedEnvironment,
            "the exit started but cannot see the strategy it was given",
        )
        .detail(format!(
            "{probe} is not readable inside the container {name}. This is how a bind mount of a path \
             the carrier does not share fails: it produces an empty directory rather than an error, \
             so the exit would run with no command line and appear to do nothing. Move the state \
             directory under a shared path, or run 'just zapret-ctr-doctor' to see what this carrier \
             shares. The container was removed."
        )))
    }

    /// Run one subcommand and return its stdout, or the refusal that names it.
    async fn output(&self, args: &[&str]) -> Result<String, PublicError> {
        let owned: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        self.output_owned(&owned, CLI_TIMEOUT).await
    }

    async fn output_owned(&self, args: &[String], limit: Duration) -> Result<String, PublicError> {
        let (program, argv) = self.invocation(args);
        let future = Command::new(&program).args(&argv).output();
        let output = tokio::time::timeout(limit, future)
            .await
            .map_err(|_| {
                PublicError::new(
                    ErrorCode::Timeout,
                    format!(
                        "{} {} did not answer",
                        self.cli,
                        args.first().map_or("", String::as_str)
                    ),
                )
                .detail(format!("waited {}s", limit.as_secs()))
            })?
            .map_err(|error| {
                PublicError::new(
                    ErrorCode::ExternalProcessFailed,
                    format!("cannot run {}", self.cli),
                )
                .detail(error.to_string())
            })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            let message = if stderr.trim().is_empty() {
                stdout.trim().to_owned()
            } else {
                stderr.trim().to_owned()
            };
            return Err(PublicError::new(
                ErrorCode::ExternalProcessFailed,
                format!(
                    "{} {} failed",
                    self.cli,
                    args.first().map_or("", String::as_str)
                ),
            )
            .detail(message));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

/// The refusal [`Carrier::detect`] returns when nothing answers.
fn unavailable(cli: &str) -> PublicError {
    PublicError::new(
        ErrorCode::UnsupportedEnvironment,
        format!("no container runtime found (tried {cli})"),
    )
    .detail(GUIDANCE)
}

/// The WSL2 daemon to use on Windows, from the environment or by discovery.
///
/// The environment is consulted first because the ecosystem tier already knows the answer and sets
/// it (`NEKOTUI_CTR_WSL_DISTRO`, and `NEKOTUI_CTR_WSL_DOCKER_HOST` when the daemon is at the socket
/// `zapret-ctr-carrier` starts); discovery is the fallback that makes a product launched without the
/// script (`just run-package`) still choose the carrier that can desynchronise.
///
/// Discovery asks each **running** distribution in turn, and only accepts one whose `dockerd`
/// answers. A distribution that is not running is not started — starting one changes the machine and
/// costs minutes — and `docker-desktop` is skipped because it is Docker Desktop's own distribution,
/// not a native daemon.
#[cfg(windows)]
async fn detect_wsl() -> Option<WslCarrier> {
    let non_empty = |name: &str| {
        std::env::var(name)
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    if let Some(distro) = non_empty("NEKOTUI_CTR_WSL_DISTRO") {
        return Some(WslCarrier {
            distro,
            docker_host: non_empty("NEKOTUI_CTR_WSL_DOCKER_HOST"),
        });
    }
    let output = Command::new("wsl")
        .args(["-l", "--running", "-q"])
        .output()
        .await
        .ok()?;
    for distro in decode_wsl_names(&output.stdout) {
        if distro.starts_with("docker-desktop") {
            continue;
        }
        // The socket `zapret-ctr-carrier` starts first, because Docker Desktop's WSL integration
        // replaces a distribution's own `/var/run/docker.sock` with its own: asking there succeeds and
        // reports `Docker Desktop (containerized)`, which is not a carrier. Only a daemon that names
        // the distribution is accepted, and only after the native socket has been tried.
        let custom = "unix:///run/nekotui-docker/docker.sock";
        if wsl_docker_answers(&distro, Some(custom)).await {
            return Some(WslCarrier {
                distro,
                docker_host: Some(custom.to_owned()),
            });
        }
        if wsl_docker_answers(&distro, None).await {
            return Some(WslCarrier {
                distro,
                docker_host: None,
            });
        }
    }
    None
}

/// Whether a **native** `dockerd` answers inside `distro`, at `host` or at the distribution's default
/// socket.
///
/// Answering is not enough. Docker Desktop's WSL integration replaces the distribution's default
/// `/var/run/docker.sock`, so `docker info` there succeeds and reports `Docker Desktop
/// (containerized)` — the carrier that cannot forward at L3. The daemon's own `OperatingSystem` is
/// what separates the two: Docker Desktop names itself on every platform, a native `dockerd` names the
/// distribution. So this is true only for a daemon that names something other than Docker Desktop.
#[cfg(windows)]
async fn wsl_docker_answers(distro: &str, host: Option<&str>) -> bool {
    let mut args = vec!["-d", distro, "-u", "root", "--", "docker"];
    if let Some(host) = host {
        args.push("-H");
        args.push(host);
    }
    args.push("info");
    args.push("--format");
    args.push("{{.OperatingSystem}}");
    match Command::new("wsl").args(&args).output().await {
        Ok(output) if output.status.success() => {
            let os = String::from_utf8_lossy(&output.stdout);
            let os = os.trim();
            !os.is_empty() && !os.contains("Docker Desktop")
        }
        _ => false,
    }
}

/// The distribution names in `wsl -l -q` output.
///
/// `wsl` writes UTF-16LE on Windows, so the bytes arrive with a NUL after almost every character and
/// decoding them as UTF-8 would produce a string no `wsl -d` accepts; a localized error line can also
/// be present as a line of its own. Both are handled by noticing the NULs, decoding accordingly, and
/// keeping only strings that can be a distribution name.
#[cfg(windows)]
fn decode_wsl_names(bytes: &[u8]) -> Vec<String> {
    let text = if bytes.contains(&0) {
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    text.split(['\r', '\n'])
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter(|line| {
            line.chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        })
        .map(str::to_owned)
        .collect()
}

/// A host path in the spelling a WSL2 distribution uses for it.
fn wsl_mount_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    let slash = text.replace('\\', "/");
    translate_drive_path(&slash).unwrap_or(slash)
}

/// Rewrite a Windows drive path (`C:/Users/…`) to its `/mnt/<drive>/…` spelling.
///
/// `None` when `path` is not a drive path, which is the case for a path that is already a Linux one
/// or for a relative path; the caller keeps those unchanged.
fn translate_drive_path(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    let is_drive = bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes.get(2), Some(b'/') | Some(b'\\'));
    if !is_drive {
        return None;
    }
    let drive = char::from(bytes[0]).to_ascii_lowercase();
    let rest = path[2..].replace('\\', "/");
    let rest = rest.trim_start_matches('/');
    Some(format!("/mnt/{drive}/{rest}"))
}

/// Where a caller can find the bundle directory for a port, without knowing the layout.
///
/// A convenience for the CLI and the TUI, and the reason [`crate::zapret::exit`] does not need to
/// know about [`neko_platform::AppPaths`].
#[must_use]
pub fn bundle_dir(exits_root: &Path, host_port: u16) -> PathBuf {
    exits_root.join(host_port.to_string())
}

/// A carrier that *describes* an image without having found a runtime.
///
/// Test-only, and only for the tests that need to describe a container rather than run one: every
/// production path goes through [`Carrier::detect`], and a carrier built without detection is one
/// that was never checked to exist. Nothing reachable through this constructor runs a command.
#[cfg(test)]
impl Carrier {
    pub(crate) fn described_for_tests(image: &str) -> Self {
        Self {
            cli: "docker".to_owned(),
            image: image.to_owned(),
            wsl: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zapret::exit;

    #[test]
    fn the_listing_format_asks_for_the_labels_the_records_are_built_from() {
        // A rename that reached the constants and not the format string would make every exit look
        // label-less, and a label-less exit reads exactly like "no exits are running" — the failure
        // mode where the product reports the opposite of the truth.
        for label in [
            exit::LABEL_PORT,
            exit::LABEL_STRATEGY,
            exit::LABEL_ENGINE,
            exit::LABEL_QUEUE,
            exit::LABEL_LAN,
            exit::LABEL_ROLE,
        ] {
            assert!(
                LIST_FORMAT.contains(label),
                "{label} is missing from the listing format"
            );
        }
        assert!(LIST_FORMAT.contains("{{.Names}}"));
        assert!(LIST_FORMAT.contains("{{.Status}}"));
        // Seven tabs, so eight fields: the parser reads positionally and a missing separator would
        // silently shift every column.
        assert_eq!(LIST_FORMAT.matches(r"\t").count(), 7);
    }

    #[test]
    fn the_listing_filter_is_the_marker_label_not_the_name_prefix() {
        // A name is something a user can reproduce by hand. Filtering on it would let a container
        // this product did not start be reported as an exit and removed by `exit down --all`.
        assert!(LIST_FILTER.contains(exit::LABEL_MARK));
        assert!(LIST_FILTER.contains(exit::MARK_VALUE));
        assert!(!LIST_FILTER.contains(exit::NAME_PREFIX));
    }

    #[test]
    fn the_labels_carry_every_choice_the_caller_made() {
        let spec = ExitRun {
            name: exit::container_name(2081),
            host_port: 2081,
            container_port: exit::CONTAINER_SOCKS_PORT,
            strategy: "general-alt9",
            engine: EngineFamily::Nfqws1,
            queue: exit::QUEUE,
            bundle_dir: Path::new("/tmp/bundle"),
            assets_dir: Path::new("/tmp/bundle/assets"),
            resolver: "1.1.1.1",
            share_lan: false,
            role: exit::ZapretExitRole::Transport,
        };
        let labels = spec.labels();
        assert!(labels.contains(&format!("{}=1", exit::LABEL_MARK)));
        assert!(labels.contains(&format!("{}={}", exit::LABEL_STRATEGY, "general-alt9")));
        assert!(labels.contains(&format!("{}={}", exit::LABEL_ENGINE, "nfqws")));
        assert!(labels.contains(&format!("{}={}", exit::LABEL_PORT, 2081)));
        assert!(labels.contains(&format!("{}={}", exit::LABEL_QUEUE, exit::QUEUE)));
        assert!(labels.contains(&format!("{}=0", exit::LABEL_LAN)));
        assert!(labels.contains(&format!("{}=transport", exit::LABEL_ROLE)));
    }

    #[test]
    fn a_probe_exit_writes_the_probe_role_and_a_channel_the_transport_one() {
        // The label is the only thing that survives the container: a probe exit and a channel are the
        // same `docker run`, so if the role were not written here the list would report a test's
        // instrument as a channel a user can route through.
        let mut spec = ExitRun {
            name: exit::container_name(2081),
            host_port: 2081,
            container_port: exit::CONTAINER_SOCKS_PORT,
            strategy: "general-alt9",
            engine: EngineFamily::Nfqws1,
            queue: exit::QUEUE,
            bundle_dir: Path::new("/tmp/bundle"),
            assets_dir: Path::new("/tmp/bundle/assets"),
            resolver: "1.1.1.1",
            share_lan: false,
            role: exit::ZapretExitRole::Transport,
        };
        assert!(
            spec.labels()
                .contains(&format!("{}=transport", exit::LABEL_ROLE))
        );
        spec.role = exit::ZapretExitRole::Probe;
        assert!(
            spec.labels()
                .contains(&format!("{}=probe", exit::LABEL_ROLE))
        );
    }

    #[test]
    fn the_guidance_names_both_ecosystem_commands_and_the_products_own() {
        // Three tiers in one message: the two the ecosystem owns and the one the product owns. A
        // guidance that only said "install docker" would leave the user with a runtime and no image.
        assert!(GUIDANCE.contains("zapret-ctr-carrier"));
        assert!(GUIDANCE.contains("zapret-ctr-doctor"));
        assert!(GUIDANCE.contains("zapret-ctr-setup"));
        assert!(GUIDANCE.contains("nekotui zapret exit up"));
    }

    #[test]
    fn a_bundle_directory_is_keyed_by_the_published_port() {
        // The port is the exit's identity, so the directory is too — and this is the one place the
        // layout is written down for callers that only have the root.
        let root = Path::new("/state/exits");
        assert_eq!(bundle_dir(root, 2081), root.join("2081"));
    }

    #[test]
    fn a_windows_drive_path_is_rewritten_for_the_distribution() {
        // A Linux `dockerd` cannot interpret `C:\…`, and a bind mount it cannot resolve is an empty
        // directory rather than an error — so the translation is what keeps the exit's bundle
        // visible inside the container on the WSL2 carrier.
        assert_eq!(
            wsl_mount_path(Path::new(
                r"C:\Users\User\AppData\Local\NekoTUI\zapret-ctr\exits\2082"
            )),
            "/mnt/c/Users/User/AppData/Local/NekoTUI/zapret-ctr/exits/2082"
        );
        // A forward-slashed drive path is the same path, and the drive letter is lowercased.
        assert_eq!(
            wsl_mount_path(Path::new("D:/Xeon/dev/nekoray_tui4_rust/target")),
            "/mnt/d/Xeon/dev/nekoray_tui4_rust/target"
        );
        // A path that is already a Linux one is untouched, and a relative one keeps its meaning.
        assert_eq!(
            wsl_mount_path(Path::new("/var/lib/nekotui")),
            "/var/lib/nekotui"
        );
        assert_eq!(
            wsl_mount_path(Path::new("target/dev-home")),
            "target/dev-home"
        );
        assert_eq!(translate_drive_path("target/dev-home"), None);
    }

    #[test]
    fn the_wsl_transport_is_the_only_thing_that_rewrites_a_mount_path() {
        // The direct carriers pass their paths through untouched: only the WSL2 carrier sees a Linux
        // daemon whose bind mounts need the `/mnt/…` spelling.
        let direct = Carrier {
            cli: "docker".to_owned(),
            image: "nekotui-zapret-exit:latest".to_owned(),
            wsl: None,
        };
        assert_eq!(
            direct.mount_path(Path::new(r"C:\state\exits\2082")),
            r"C:\state\exits\2082"
        );
        assert_eq!(
            direct.invocation(&["ps".to_owned()]),
            ("docker".to_owned(), vec!["ps".to_owned()])
        );

        let over_wsl = Carrier {
            cli: "docker".to_owned(),
            image: "nekotui-zapret-exit:latest".to_owned(),
            wsl: Some(WslCarrier {
                distro: "Ubuntu".to_owned(),
                docker_host: Some("unix:///run/nekotui-docker/docker.sock".to_owned()),
            }),
        };
        // The command becomes the `wsl … docker …` spelling, with the daemon's socket named.
        let (program, argv) = over_wsl.invocation(&["ps".to_owned()]);
        assert_eq!(program, "wsl");
        assert_eq!(
            argv.join(" "),
            "-d Ubuntu -u root -- docker -H unix:///run/nekotui-docker/docker.sock ps"
        );
        assert_eq!(
            over_wsl.mount_path(Path::new(r"C:\state\exits\2082")),
            "/mnt/c/state/exits/2082"
        );
    }

    #[cfg(windows)]
    #[test]
    fn wsl_names_are_decoded_from_bytes_and_a_non_name_is_dropped() {
        // `wsl -l -q` is UTF-16LE on this platform, and a localized error line can travel on as if
        // it were a distribution name; both are what a naive UTF-8 read gets wrong.
        let utf16: Vec<u8> = "Ubuntu\r\n\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(decode_wsl_names(&utf16), vec!["Ubuntu".to_owned()]);
        assert_eq!(
            decode_wsl_names(b"Ubuntu\r\nrancher-desktop\r\n"),
            vec!["Ubuntu".to_owned(), "rancher-desktop".to_owned()]
        );
        // A message with spaces and punctuation is not a name.
        assert!(decode_wsl_names(b"WSL_E_DISTRO_NOT_FOUND: something").is_empty());
    }

    #[test]
    fn a_published_port_names_its_transport_and_confines_itself_to_loopback() {
        // The transport is written out rather than implied: docker's `-p` defaults to TCP, so a UDP
        // mapping that forgot the suffix would leave a resolver that answers over TCP and never
        // receives the UDP query every stub resolver sends first — a failure that reads as "the
        // resolver is down".
        assert_eq!(
            PortPublish::loopback(53, 53, PortProtocol::Udp).render(),
            "127.0.0.1:53:53/udp"
        );
        assert_eq!(
            PortPublish::loopback(53, 53, PortProtocol::Tcp).render(),
            "127.0.0.1:53:53"
        );
        // The host port and the container port are separate choices, which is the whole reason the
        // type carries both.
        assert_eq!(
            PortPublish::loopback(35353, 53, PortProtocol::Udp).render(),
            "127.0.0.1:35353:53/udp"
        );
        assert!(PortPublish::loopback(53, 53, PortProtocol::Udp).is_loopback());
        // Both families: a `::1`-only mapping is as unreachable from the network as a `127.0.0.1`
        // one, and a check that knew only the IPv4 spelling would call it exposed.
        let mut v6 = PortPublish::loopback(53, 53, PortProtocol::Udp);
        v6.host_ip = "::1".to_owned();
        assert!(v6.is_loopback());
        let mut exposed = PortPublish::loopback(53, 53, PortProtocol::Udp);
        exposed.host_ip = "0.0.0.0".to_owned();
        assert!(!exposed.is_loopback());
    }

    #[test]
    fn a_container_run_writes_every_choice_and_grants_nothing_it_was_not_given() {
        // The reason a second entry point exists rather than a wider `ExitRun`: this one adds no
        // capability of its own. `run` hands an exit `NET_ADMIN`/`NET_RAW`; a container described
        // here gets exactly what its spec names, which for a resolver is nothing.
        let carrier = Carrier {
            cli: "docker".to_owned(),
            image: "adguard/adguardhome:v0.107.79".to_owned(),
            wsl: None,
        };
        let spec = ContainerRun {
            name: "nekotui-dns".to_owned(),
            ports: vec![
                PortPublish::loopback(53, 53, PortProtocol::Udp),
                PortPublish::loopback(53, 53, PortProtocol::Tcp),
                PortPublish::loopback(3000, 3000, PortProtocol::Tcp),
            ],
            labels: vec![("nekotui.dns".to_owned(), "1".to_owned())],
            env: vec![("TZ".to_owned(), "UTC".to_owned())],
            mounts: vec![Mount {
                source: PathBuf::from("/state/dns/conf"),
                target: "/opt/adguardhome/conf".to_owned(),
                read_only: false,
            }],
            caps: Vec::new(),
            restart: Some(RestartPolicy::UnlessStopped),
            resolver: None,
            command: vec!["--no-check-update".to_owned()],
        };
        let line = carrier.container_argv(&spec).join(" ");
        assert!(line.starts_with("run -d --name nekotui-dns"), "{line}");
        // Both halves of the 53 mapping, because either one alone is a resolver that half works.
        assert!(line.contains("-p 127.0.0.1:53:53/udp"), "{line}");
        assert!(line.contains("-p 127.0.0.1:53:53 "), "{line}");
        assert!(line.contains("-p 127.0.0.1:3000:3000"), "{line}");
        assert!(line.contains("--label nekotui.dns=1"), "{line}");
        assert!(line.contains("--env TZ=UTC"), "{line}");
        // A writable mount writes no `:ro`, which is what lets the resolver rewrite the config it was
        // handed — the opposite of the exit's read-only bundle, and the reason the flag is explicit.
        assert!(
            line.contains("-v /state/dns/conf:/opt/adguardhome/conf "),
            "{line}"
        );
        assert!(!line.contains(":ro"), "{line}");
        assert!(line.contains("--restart unless-stopped"), "{line}");
        // No capability at all, and no `--dns`: a resolver container must not inherit the host's
        // resolver, since closing that leak is the reason it exists.
        assert!(!line.contains("--cap-add"), "{line}");
        assert!(!line.contains("--dns"), "{line}");
        // The image is the last thing before the command, so the command belongs to the image rather
        // than being read as an argument of the runtime.
        assert!(
            line.ends_with("adguard/adguardhome:v0.107.79 --no-check-update"),
            "{line}"
        );
    }

    #[test]
    fn a_read_only_mount_is_marked_and_an_explicit_resolver_is_written_verbatim() {
        let carrier = Carrier {
            cli: "docker".to_owned(),
            image: "img".to_owned(),
            wsl: None,
        };
        let spec = ContainerRun {
            name: "c".to_owned(),
            ports: Vec::new(),
            labels: Vec::new(),
            env: Vec::new(),
            mounts: vec![Mount {
                source: PathBuf::from("/a"),
                target: "/b".to_owned(),
                read_only: true,
            }],
            caps: vec!["NET_RAW".to_owned()],
            // `None` is the runtime's default, and it is *not* written as `--restart no`: a caller
            // that made no choice should not have one made for it on the command line.
            restart: None,
            resolver: Some("1.1.1.1"),
            command: Vec::new(),
        };
        let line = carrier.container_argv(&spec).join(" ");
        assert!(line.contains("-v /a:/b:ro"), "{line}");
        // The resolver is the spec's, verbatim — the exit path depends on the same property, which is
        // what keeps a container's resolver from ever being "whatever the host happens to have".
        assert!(line.contains("--dns 1.1.1.1"), "{line}");
        assert!(line.contains("--cap-add NET_RAW"), "{line}");
        assert!(!line.contains("--restart"), "{line}");
        // An empty command leaves the image's own default in place.
        assert!(line.ends_with("img"), "{line}");
    }

    #[test]
    fn the_restart_policies_are_the_two_the_module_uses() {
        // An exit must never be resurrected silently (`no`), and a resolver must be (`unless-stopped`).
        // Two spellings, because the runtime's vocabulary is what reaches the command line.
        assert_eq!(RestartPolicy::No.as_str(), "no");
        assert_eq!(RestartPolicy::UnlessStopped.as_str(), "unless-stopped");
    }
}
