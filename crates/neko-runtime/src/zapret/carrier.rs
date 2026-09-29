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
//! # The one check that is *not* delegated, because it fails silently
//!
//! A bind mount of a host path the carrier does not share yields an **empty directory**, not an
//! error. The exit then starts with no `argv.txt` and the failure surfaces as "the strategy is not
//! doing anything". [`Carrier::run`] therefore verifies the bundle is visible *inside* the container
//! before it reports success, and tears the container down if it is not — a check that costs one
//! `exec` and replaces a class of bug report that has no other symptom.

use crate::zapret::exit;
use neko_domain::{ErrorCode, PublicError};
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
  just zapret-ctr-doctor     what this machine can do, and what to install if it cannot
  just zapret-ctr-setup      check the carrier, build the exit image, convert the strategy corpus
then nekotui owns the exits:  nekotui zapret exit up <strategy>";

/// The container runtime's CLI, resolved once per command.
///
/// Holds the **executable name** rather than a path: the OS resolves it against `PATH` on every
/// invocation, so a user who installs Docker after starting nekotui does not have to restart it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Carrier {
    cli: String,
    image: String,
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
    pub strategy: &'a str,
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
            };
            return if carrier.answers().await {
                Ok(carrier)
            } else {
                Err(unavailable(&carrier.cli))
            };
        }
        for cli in ["docker", "podman"] {
            let carrier = Self {
                cli: cli.to_owned(),
                image: image.clone(),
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
            format!("{}:{}:ro", spec.bundle_dir.display(), exit::MOUNT_DIR),
            "-v".to_owned(),
            format!("{}:{}:ro", spec.assets_dir.display(), exit::ENGINE_CWD),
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
        let future = Command::new(&self.cli).args(args).output();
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

/// Where a caller can find the bundle directory for a port, without knowing the layout.
///
/// A convenience for the CLI and the TUI, and the reason [`crate::zapret::exit`] does not need to
/// know about [`neko_platform::AppPaths`].
#[must_use]
pub fn bundle_dir(exits_root: &Path, host_port: u16) -> PathBuf {
    exits_root.join(host_port.to_string())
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
        // Six tabs, so seven fields: the parser reads positionally and a missing separator would
        // silently shift every column.
        assert_eq!(LIST_FORMAT.matches(r"\t").count(), 6);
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
}
