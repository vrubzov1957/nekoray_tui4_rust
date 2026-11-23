//! The container exit's **host half**: a compiled strategy rendered into a directory a container can
//! be started from (handbook §4-§5, §11.3).
//!
//! # What this module is for, and what it is deliberately not
//!
//! A zapret container exit runs `nfqws` inside a netns that *is* the scope (ADR-0041), and the
//! handbook's decision Р8 is that there is **no protocol** between the host and the container: the
//! host compiles, the container executes, and the only two things that cross the boundary are a
//! directory of files and a published loopback port. This module is the first of those two — the
//! "host compiles" half, written down as a function instead of as a shell pipeline in a recipe.
//!
//! It is **not** the container's supervisor, and it starts nothing. Three reasons it lives here
//! rather than in `scripts/`:
//!
//! * the strategy -> argv step is [`crate::zapret::compile`], and re-deriving it in shell would be a
//!   second implementation of the thing the spike proved was wrong once already
//!   (`zapret-container-carrier-verdict.md` §2);
//! * the nft batch is [`crate::zapret::capture::ruleset`], and the batch the container installs must
//!   be the batch the host would install, byte for byte — including the `0x40000000` exclusion that
//!   keeps the engine's own injections out of its own queue;
//! * the asset names are resolved by [`crate::zapret::assets::materialise`], which is the same code
//!   that fills a host engine's working directory.
//!
//! # The invariant that makes the two tiers one tier
//!
//! [`argv_with_queue`] is the **single** place the queue flag is added, and both callers use it:
//! [`crate::zapret::engines::NfqwsEngine`] for a host engine, and [`plan`] for an exit. That is not
//! tidiness — `nfqws` on Linux defaults `params.qnum` to `-1` and refuses to start without
//! `--qnum`, and the queue number is also what [`crate::zapret::capture`] renders into the rule. A
//! second place that spelled the flag could disagree with the rule, and the failure would be an
//! engine bound to a queue nothing feeds: alive, and desynchronising nothing.
//!
//! # Why the assets go in a subdirectory
//!
//! The container mounts two things: the directory holding [`ARGV_FILE`] and [`RULE_FILE`] read-only
//! at [`MOUNT_DIR`], and [`ASSETS_DIR`] read-only as the engine's **working directory** — because
//! `nfqws` opens the names in its argv verbatim against its cwd and never reads `EXEDIR` (see
//! [`crate::zapret::engines::nfqws`]). Keeping them apart is what stops a strategy that references
//! an asset called `argv.txt` from colliding with this module's own file: the engine's working
//! directory then contains exactly the names the strategy asked for, and nothing of ours.
//!
//! # The one thing the entrypoint cannot represent
//!
//! [`ARGV_FILE`] holds one token per line, and the container's entrypoint reads it as lines — one
//! `read` per token, handed on with `"$@"`, so no splitting and no pathname expansion (ADR-0094).
//! The format's own limits are therefore the whole of the contract: a token may hold any byte
//! **except a newline**, and no token may be empty. Both are refused by [`write`] rather than
//! written, because either one would produce an engine that starts with a command line nobody
//! compiled — the class of failure this whole track exists to stop producing.
//!
//! Whitespace used to be on that list, and is deliberately not any more. The entrypoint word-split
//! the file, so `--name=Все сайты (айпи)` — a profile name ZapretGUI's own zapret2 presets carry —
//! arrived as three arguments and the strategy was refused outright. That made two shipped presets
//! unrunnable and aborted the sweep that met them; the label is now canonicalised before it is
//! written (see [`crate::zapret::compile_nfqws2`]), and the reader was corrected to the format it
//! was always documented to read.
//!
//! # Two ports and one shared pool, which is what makes an exit an AUX
//!
//! An exit involves two ports that cross a boundary, and one that does not:
//!
//! | Port | Owner | Range | What it is |
//! |---|---|---|---|
//! | the **published port** | nekotui, per exit | the first AUX slot above the base | where the container's SOCKS appears on the host — the address a client dials |
//! | [`CONTAINER_SOCKS_PORT`] | the image, fixed | 1080 | inside the netns, the traffic `nfqws` desynchronises |
//! | `cfg.socks_port` | nekotui | the base, 2080 by default | the **Primary** listener, which an exit must never take |
//!
//! The published port is drawn from the **same pool** as nekotui's auxiliary SOCKS listeners, because
//! an exit *is* an auxiliary channel (ADR-0042): a client points at `127.0.0.1:2083` whether 2083 is a
//! VPN AUX or a zapret exit. That makes the pool one namespace with two writers — the runtime's
//! listener allocator and this one — so allocation is [`crate::ports::allocate_reserved`] with the
//! runtime's ports and the running exits' ports in the reserved set. The alternative, which this
//! track's first version took, was a range of its own (`12081+`); it made an exit a second class of
//! foot-out with a number no client configuration could be reused for. See `ADR-0047`.
//!
//! The data path is therefore `app -> 127.0.0.1:<208x> (the container's published SOCKS) -> nfqws ->
//! out`. **nekotui chooses which exit a slot points at** by choosing which port is published, and
//! nothing about that choice belongs to a build script: a script that publishes a port has chosen a
//! strategy, which is exactly the inversion this module's port contract exists to make impossible.
//!
//! # The container's own resolver
//!
//! [`SINGBOX_FILE`] is rendered here rather than left to the caller for the same reason [`RULE_FILE`]
//! is: it encodes a decision that was *measured* (`zapret-container-carrier-verdict.md` §5) and that
//! a second implementation would get wrong. The exit resolves through **DNS-over-TLS on 853**, which
//! is deliberately outside the capture window, because `nfqws` does not handle DNS at all: with a
//! poisoned resolver the exit cannot reach the name it exists to unblock, however well the
//! desynchronisation works. See [`ExitNetwork`].

use crate::zapret::{
    CompileTarget, CompiledZapretConfig, IncompatibleField, assets, capture, engines::DEFAULT_QUEUE,
};
use neko_domain::{AssetRef, EngineFamily, ErrorCode, PublicError};
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

/// The file the container's entrypoint reads the command line from: one token per line.
pub const ARGV_FILE: &str = "argv.txt";

/// The file the entrypoint installs with `nft -f` before it starts the engine.
///
/// Absent when the strategy declares no capture window, which is not an error: a strategy with no
/// window is a legitimate strategy, and the entrypoint's job is to install the rule *if* there is
/// one.
pub const RULE_FILE: &str = "rule.nft";

/// The container's own `sing-box` document: the SOCKS listener the host publishes, and the resolver
/// the exit uses instead of the carrier's.
///
/// Rendered by [`write`] from an [`ExitNetwork`], mounted read-only at [`MOUNT_DIR`] beside
/// [`ARGV_FILE`].
pub const SINGBOX_FILE: &str = "singbox.json";

/// The file naming which engine the entrypoint must start (handbook §9.3).
///
/// Written for **every** exit, z1 included (`nfqws`), so the entrypoint has one format to read and
/// an older container image that does not know this file still starts `nfqws` by default. It is
/// deliberately tiny and newline-free: the entrypoint reads it with `cat`, and a newline would come
/// back as part of the shell word.
pub const ENGINE_FILE: &str = "engine";

/// The subdirectory holding the materialised assets, which the container mounts as the engine's
/// working directory.
pub const ASSETS_DIR: &str = "assets";

/// Where the container mounts the bundle's top level.
///
/// A constant rather than a literal in the script because the entrypoint, the recipe and this
/// module's docs have to agree on it, and because a wrong path here is an engine that starts in an
/// empty directory and fails to open its first hostlist.
pub const MOUNT_DIR: &str = "/etc/zapret";

/// Where the container mounts [`ASSETS_DIR`]: the working directory the engine is launched in.
pub const ENGINE_CWD: &str = "/zapret";

/// The queue number an exit uses unless a caller chooses another.
///
/// The same default a host engine uses, and deliberately the same constant: an exit and a host
/// engine never coexist on one machine (an exit *replaces* the host engine on the container track),
/// and if they ever did, two engines on one queue is a bug this sharing makes visible.
pub const QUEUE: u16 = DEFAULT_QUEUE;

/// Where the container's SOCKS listener listens **inside** its own netns.
///
/// Fixed, because the image is built once and a strategy is chosen later: the port is part of the
/// image's contract with the host, not of any particular strategy. 1080 is the conventional SOCKS
/// port, and it is deliberately outside the 208x range nekotui uses for AUX listeners — see the
/// module docs for why conflating the two ranges is the bug this contract exists to prevent.
pub const CONTAINER_SOCKS_PORT: u16 = 1080;

/// Where the container's own `sing-box` exposes its Clash API, **inside** its netns.
///
/// The exit's `sing-box` terminates the client's SOCKS connection and opens a new one, so it is the
/// one process that sees every byte and every destination of the exit's traffic. Its controller is
/// therefore the accounting source (`ADR-0208`), and the product reads exactly the endpoints it
/// already reads for its own sing-box (`/connections`).
///
/// Fixed like [`CONTAINER_SOCKS_PORT`], and for the same reason: the image is a contract, the
/// strategy is a later choice. The host publishes it on a loopback port of its own choosing; this is
/// the container side.
pub const CONTAINER_CONTROLLER_PORT: u16 = 9090;

/// How far the first auxiliary port is searched before an exit is refused.
///
/// Derived from [`neko_domain::ports::AUX_SPAN`] rather than written as a literal, because the span
/// is a property of the shared AUX block: the base moved into `neko_domain::ports` and this is the
/// half that must not be able to drift from it. Fourteen spans the fifteen AUX slots the runtime
/// model can hold (`neko_domain::ports::AUX_SLOTS`); a wider search would only hide a leak of
/// abandoned exits.
pub const HOST_PORT_SPAN: u16 = neko_domain::ports::AUX_SPAN;

/// The prefix of a container exit's name, so one is recognisable in `docker ps` without a label
/// query. The port follows, which is what makes `down 2081` and `down <strategy>` both expressible.
pub const NAME_PREFIX: &str = "nekotui-zapret-exit-";

/// The label carrying the strategy an exit runs, and the one nekotui reads to answer "which exit is
/// this".
pub const LABEL_STRATEGY: &str = "nekotui.zapret.strategy";

/// The label carrying the exit's published host port.
pub const LABEL_PORT: &str = "nekotui.zapret.port";

/// The label carrying whether the exit is published to the LAN (`1`) or to loopback (`0`).
///
/// A container label rather than a host-side field because the container **is** the state: `exit up`
/// and `exit status` read it back from the runtime, so a restart preserves it without a store of its
/// own, and the publish mapping and the reported fact cannot drift apart.
pub const LABEL_LAN: &str = "nekotui.zapret.lan";

/// The label carrying the **host** loopback port the exit's Clash API is published on.
///
/// Separate from [`LABEL_PORT`] (the SOCKS channel) because it is not a channel: nothing a user
/// dials, nothing a LAN client can reach. It exists so the accounting reader can find the controller
/// of an exit that outlived the process which started it, which is the same reason the other labels
/// are on the container (`ADR-0208`). An exit started before this label existed has no value, and is
/// simply not accounted.
pub const LABEL_CONTROLLER: &str = "nekotui.zapret.controller";

/// The label carrying why the exit exists — see [`ZapretExitRole`].
///
/// The one label that is not about *what* the exit is but about *whose* it is, and it exists because
/// the two roles are indistinguishable from the outside: both are containers running a strategy,
/// published on a loopback port, carrying the same labels. Without it the UI cannot tell a channel
/// the user established from one a measurement started, and it presented the second as the first —
/// a strategy row drawn as connected, and painted green, because a test had briefly run it.
pub const LABEL_ROLE: &str = "nekotui.zapret.role";

/// Why an exit exists, which is the one thing about it that a container label cannot otherwise say.
///
/// # The two roles, and why a role is not a detail
///
/// An exit is an AUX channel (ADR-0042), and a channel the user can route traffic through is the
/// point of the whole subsystem. A **probe** exit is not that: it is the same mechanism used as an
/// instrument, alive for the few seconds a measurement needs and then gone. Both are `Running`
/// containers with a strategy and a published port, so every reader of the exit list sees two
/// identical rows — and the UI read the probe as a channel, which drew a tested strategy as
/// connected and turned its row green. A test must not be able to claim a state the user did not
/// establish (ADR-0037), and the fix is to record the difference where the fact lives.
///
/// The role is a container label rather than a host-side field for the same reason
/// [`LABEL_LAN`] is: the container **is** the state, so the fact survives a restart and cannot drift
/// from the container it describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ZapretExitRole {
    /// A channel: what the user asked for, and what the UI may present as connected.
    ///
    /// The default, so a container started before this label existed — by an older build — keeps the
    /// meaning it was started with rather than silently becoming a probe.
    #[default]
    Transport,
    /// An instrument: started by a measurement, and never a channel.
    Probe,
}

impl ZapretExitRole {
    /// The value the label carries.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Transport => "transport",
            Self::Probe => "probe",
        }
    }

    /// The role a label value names, defaulting to [`Self::Transport`].
    ///
    /// Anything unrecognised reads as `Transport`, which is the conservative direction: a role this
    /// build does not know is one it cannot claim is a probe, and calling a channel a probe would
    /// hide a connection the user established.
    #[must_use]
    pub fn from_label(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            Some("probe") => Self::Probe,
            _ => Self::Transport,
        }
    }

    /// Whether this is an instrument rather than a channel.
    #[must_use]
    pub const fn is_probe(self) -> bool {
        matches!(self, Self::Probe)
    }
}

/// The label carrying the queue the exit's rule feeds.
pub const LABEL_QUEUE: &str = "nekotui.zapret.queue";

/// The label carrying which engine family a running exit executes (`nfqws`/`nfqws2`, handbook §9.3).
///
/// A label rather than a host-side field for the same reason [`LABEL_LAN`] is: the container is the
/// state, so the engine a running exit uses survives a restart and cannot drift from the bundle it
/// was started from.
///
/// **It is half of how a running exit is addressed, not decoration.** Since `ADR-0086` a strategy
/// name is identity only *within an engine* — `general ALT11 [flowseal]` names one row on `nfqws1`
/// and another on `nfqws2`, deliberately — so a lookup that matched [`LABEL_STRATEGY`] alone would
/// answer a question about one engine with the other engine's container: a `z1` probe run through a
/// `z2` exit, and a `z2` teardown that removed the `z1` channel. Every match on a running exit is
/// therefore on `(strategy, engine)`.
///
/// Spelled in the same `nekotui.zapret.` family as the other labels. The value it had when it was
/// declared and never written (`dev.nekotui.zapret.engine`) is not a spelling any container carries,
/// so normalising it costs no compatibility — and a second prefix inside one family is how a reader
/// concludes the two labels mean different things.
pub const LABEL_ENGINE: &str = "nekotui.zapret.engine";

/// The label that marks a container as ours.
///
/// Set to `1` on every exit and used as the *listing filter* rather than [`NAME_PREFIX`], because a
/// name is something a user can reproduce by hand: a container called
/// `nekotui-zapret-exit-2081` that this product did not start must not be reported as an exit, let
/// alone removed by `exit down --all`.
pub const LABEL_MARK: &str = "nekotui.zapret.exit";

/// The value of [`LABEL_MARK`].
pub const MARK_VALUE: &str = "1";

/// The name an exit published on `host_port` runs under.
#[must_use]
pub fn container_name(host_port: u16) -> String {
    format!("{NAME_PREFIX}{host_port}")
}

/// How an exit reaches the network, which is the container's own business rather than the host's.
///
/// Three fields rather than three arguments, because they are one decision — "how does this exit
/// resolve a name" — and because [`write`] would otherwise take four parameters of which three are
/// `u16`s and a `String`, which is a signature that can be called wrongly and still compile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitNetwork {
    /// The port the container's SOCKS listener binds inside its netns.
    pub socks_port: u16,
    /// The resolver's address. An address rather than a name: the exit must be able to resolve
    /// *this*, and a name would need the resolver it is trying to reach.
    pub resolver: String,
    /// The resolver's port. 853 for DoT, which is the point — see the module docs.
    pub resolver_port: u16,
}

impl Default for ExitNetwork {
    fn default() -> Self {
        Self {
            socks_port: CONTAINER_SOCKS_PORT,
            resolver: "1.1.1.1".to_owned(),
            resolver_port: 853,
        }
    }
}

impl ExitNetwork {
    /// The document the container runs `sing-box` from.
    ///
    /// Two decisions, both recorded because the obvious alternative is wrong:
    ///
    /// * **`type: tls` on 853, not plain DNS on 53.** The carrier's resolver answers `NXDOMAIN` for
    ///   names this exit exists to unblock, and `nfqws` does not handle DNS — so an exit inheriting
    ///   it cannot reach the resource whatever the desync does. 853 is also outside the capture
    ///   window (80/443/…), so the resolver's own connection is never desynchronised: the lookup has
    ///   to work *before* anything can be desynchronised.
    /// * **`domain_resolver` on the direct outbound**, so the name is resolved here rather than by
    ///   whatever the carrier handed the container.
    ///
    /// `listen` is `0.0.0.0` because the port is reached through the runtime's published loopback
    /// mapping, which arrives on the container's own address — not because the exit is reachable from
    /// the LAN. The mapping is what restricts it, and [`crate::zapret::carrier`] writes it as
    /// `127.0.0.1:<host>:<container>` rather than a bare `-p`.
    ///
    /// The Clash API is rendered here too. It is the accounting source (`ADR-0208`): the container's
    /// `sing-box` is the only process that sees every byte and destination of the exit's traffic, and
    /// `/connections` carries the exact shape this product already parses for its own sing-box. It
    /// binds `0.0.0.0` for the same reason the SOCKS listener does — a loopback listener inside the
    /// netns is unreachable through a published port — and the host publishes it **only** on
    /// `127.0.0.1`.
    #[must_use]
    pub fn singbox_document(&self) -> String {
        format!(
            r#"{{
  "log": {{ "level": "warn" }},
  "experimental": {{
    "clash_api": {{ "external_controller": "0.0.0.0:{controller_port}" }}
  }},
  "dns": {{
    "servers": [
      {{ "type": "tls", "tag": "resolver", "server": "{resolver}", "server_port": {resolver_port} }},
      {{ "type": "local", "tag": "local" }}
    ],
    "final": "resolver"
  }},
  "inbounds": [
    {{ "type": "socks", "tag": "in", "listen": "0.0.0.0", "listen_port": {socks_port} }}
  ],
  "outbounds": [
    {{ "type": "direct", "tag": "direct", "domain_resolver": "resolver" }}
  ]
}}
"#,
            resolver = self.resolver,
            resolver_port = self.resolver_port,
            socks_port = self.socks_port,
            controller_port = CONTAINER_CONTROLLER_PORT,
        )
    }
}

/// One exit as the runtime reports it, parsed from the `--format` line
/// [`crate::zapret::carrier`] asks for.
///
/// A parsed record rather than a `docker inspect` call per exit, because the questions nekotui asks
/// are all answered by the list: which ports are taken, which strategy runs where, and whether the
/// container is up. Asking per exit would be one process per question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitRecord {
    /// The container's name, which [`container_name`] produced.
    pub name: String,
    /// The published host port, or `None` when the container carries no port label — which is the
    /// state a container this product did not start is in, and the reason it is an `Option` rather
    /// than a default.
    pub host_port: Option<u16>,
    /// The strategy the exit runs, or `None` when the label is absent.
    ///
    /// Not an identity on its own: `ADR-0086` gives the two engines the same names on purpose, so
    /// this pairs with [`Self::engine`] to name one container.
    pub strategy: Option<String>,
    /// The engine family the exit executes, or `None` for a container started before the label was
    /// written.
    ///
    /// Read from [`LABEL_ENGINE`] through [`EngineFamily::from_display_name`] — the same pair that
    /// wrote it — so a value this build does not recognise stays `None` rather than defaulting to the
    /// engine the caller has in mind. That distinction is the whole point: assuming the engine is what
    /// made a `z1` measurement run through a `z2` exit.
    pub engine: Option<EngineFamily>,
    /// The queue the exit's rule feeds.
    pub queue: Option<u16>,
    /// The host loopback port of the exit's Clash API, or `None` for a container started before the
    /// label existed.
    ///
    /// The accounting reader's only way to find the API of an exit that outlived the process which
    /// started it (`ADR-0208`). `None` is not an error: an exit without it is an exit this build
    /// cannot account, and it keeps running.
    pub controller_port: Option<u16>,
    /// Whether the exit is published to the LAN (`0.0.0.0`) rather than to loopback.
    ///
    /// Read from [`LABEL_LAN`], so it is the fact the container was started with rather than a
    /// cache. A container started before the label existed carries no value and is reported as
    /// loopback-only, which is what it in fact is.
    pub share_lan: bool,
    /// The runtime's own status line, verbatim. Not parsed: `Up 2 minutes` and `Exited (1) 3
    /// seconds ago` are the runtime's vocabulary and re-spelling it here would be a second
    /// implementation of `docker ps`.
    pub state: String,
    /// Whether the exit is a channel or an instrument. See [`ZapretExitRole`].
    ///
    /// Read from [`LABEL_ROLE`], so it is the fact the container was started with. A container
    /// started before the label existed reads as [`ZapretExitRole::Transport`], which is what it in
    /// fact is — that is the whole reason the default is the channel and not the instrument.
    pub role: ZapretExitRole,
}

impl ExitRecord {
    /// Whether the runtime calls this exit running.
    ///
    /// The prefix test is the whole check: a runtime reports a running container's status as
    /// `Up …`, and everything else it can say (`Exited`, `Created`, `Restarting`, `Paused`) means the
    /// exit is not currently steering anything.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.state.starts_with("Up")
    }

    /// Whether this exit is a channel a user can route traffic through.
    ///
    /// The question every UI reader of the exit list actually has, asked once here rather than
    /// spelled as `!record.role.is_probe()` at each site.
    #[must_use]
    pub const fn is_transport(&self) -> bool {
        !self.role.is_probe()
    }
}

/// Parse the tab-separated lines [`crate::zapret::carrier::LIST_FORMAT`] produces.
///
/// A line with fewer fields than expected is skipped rather than reported: the runtime's `--format`
/// output is a table, and a malformed row is a runtime this product does not know, not an exit. The
/// caller sees the exits it can act on and nothing else.
#[must_use]
pub fn parse_records(output: &str) -> Vec<ExitRecord> {
    output
        .lines()
        .filter_map(|line| {
            let mut fields = line.trim_end().split('\t');
            let name = fields.next()?.trim();
            if name.is_empty() {
                return None;
            }
            let label = |value: Option<&str>| -> Option<String> {
                value
                    .map(str::trim)
                    .filter(|value| !value.is_empty() && *value != "<no value>")
                    .map(str::to_owned)
            };
            let host_port = label(fields.next()).and_then(|value| value.parse::<u16>().ok());
            let strategy = label(fields.next());
            let queue = label(fields.next()).and_then(|value| value.parse::<u16>().ok());
            // `1` is the only value that means LAN; anything else — `0`, an empty label, a container
            // started before the label existed — is loopback-only, which is the conservative reading
            // and the one that matches how such a container was actually published.
            let share_lan = label(fields.next()).is_some_and(|value| value == "1");
            // Read from the label rather than defaulted at the call site, and read *before* the
            // status so a field this build does not know cannot shift the one after it.
            let role = ZapretExitRole::from_label(fields.next().map(str::trim));
            // The engine half of the exit's identity (`ADR-0086`). Read positionally beside the
            // role, and for the same reason: everything before `.Status` is a label, and `.Status`
            // is the trailing remainder.
            let engine =
                label(fields.next()).and_then(|value| EngineFamily::from_display_name(&value));
            // The accounting API's host port. Read after the engine and before the status, and
            // treated like every other label: a container from a build without it answers
            // `<no value>` and reads as "not accounted" rather than being matched by a default.
            let controller_port = label(fields.next()).and_then(|value| value.parse::<u16>().ok());
            let state = fields.next().unwrap_or_default().trim().to_owned();
            Some(ExitRecord {
                name: name.to_owned(),
                host_port,
                strategy,
                engine,
                queue,
                controller_port,
                share_lan,
                state,
                role,
            })
        })
        .collect()
}

/// A strategy rendered for a container, before anything is written.
///
/// Holding one is not proof that a container can be started: the assets are still `AssetRef`s
/// pointing into the content-addressed store, and [`write`] is what turns those into files. The
/// split exists because the two halves fail for different reasons — `plan` fails on a strategy this
/// target cannot express, `write` fails on the filesystem — and a caller that wants to report the
/// first without having touched the disk can.
#[derive(Debug, Clone)]
pub struct ExitPlan {
    target: CompileTarget,
    queue: u16,
    argv: Vec<OsString>,
    rule: Option<String>,
    assets: Vec<AssetRef>,
    dropped: Vec<IncompatibleField>,
}

impl ExitPlan {
    /// The queue the rule feeds and the engine binds.
    #[must_use]
    pub const fn queue(&self) -> u16 {
        self.queue
    }

    /// The complete command line, `--qnum` first.
    #[must_use]
    pub fn argv(&self) -> &[OsString] {
        &self.argv
    }

    /// The nftables batch, or `None` when the strategy declares no capture window.
    #[must_use]
    pub fn rule(&self) -> Option<&str> {
        self.rule.as_deref()
    }

    /// The assets that have to be materialised before the engine can open them.
    #[must_use]
    pub fn assets(&self) -> &[AssetRef] {
        &self.assets
    }

    /// The fields the compiler could not express for this target, for a caller that reports them
    /// rather than refusing (handbook §9.3 step 4).
    #[must_use]
    pub fn dropped(&self) -> &[IncompatibleField] {
        &self.dropped
    }

    /// The target this plan was built for — [`CompileTarget::NfqwsArgv`] for a z1 strategy or
    /// [`CompileTarget::Nfqws2Argv`] for a zapret2 one (handbook §9.3).
    #[must_use]
    pub const fn target(&self) -> CompileTarget {
        self.target
    }

    /// The engine binary the entrypoint must start, as [`ENGINE_FILE`] spells it.
    #[must_use]
    pub const fn engine_name(&self) -> &'static str {
        match self.target {
            CompileTarget::Nfqws2Argv => "nfqws2",
            // `plan` refuses every non-nfqueue target before constructing a plan, so this is the
            // answer the entrypoint wants for anything that can get here.
            _ => "nfqws",
        }
    }
}

/// What [`write`] put on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitBundle {
    /// The directory the container's two mounts come from.
    pub dir: PathBuf,
    /// The command line, one token per line.
    pub argv: PathBuf,
    /// The nft batch, when the strategy declared a window.
    pub rule: Option<PathBuf>,
    /// The container's own `sing-box` document.
    pub singbox: PathBuf,
    /// The engine's working directory.
    pub assets_dir: PathBuf,
    /// The asset names materialised into [`Self::assets_dir`], in the order the strategy references
    /// them.
    pub assets: Vec<String>,
    /// The `engine` file naming the binary the entrypoint starts.
    pub engine: PathBuf,
}

impl ExitBundle {
    /// How many tokens the command line has, for a log line that distinguishes "the strategy is
    /// empty" from "the strategy is nine profiles long".
    #[must_use]
    pub fn tokens(&self) -> usize {
        // One token per line, and the file always ends with a newline, so the line count is the
        // token count — but this is read back rather than remembered so that the count a caller
        // reports is the count the container will actually see.
        fs::read_to_string(&self.argv)
            .map(|text| text.lines().count())
            .unwrap_or_default()
    }
}

/// The command line `config` compiles to, with the queue flag the engine cannot run without.
///
/// The one place `--qnum` is added, shared by [`plan`] and
/// [`crate::zapret::engines::NfqwsEngine`] — see the module docs for why sharing it is a correctness
/// property rather than a convenience.
///
/// # Errors
///
/// [`ErrorCode::InvalidArgument`] when `config` was compiled for another engine. A `winws` argv or a
/// `zapretd` document reaching an `nfqws` command line is a wiring bug, and running either through
/// `nfqws` would be nonsense rather than a harmless no-op.
pub fn argv_with_queue(
    config: &CompiledZapretConfig,
    queue: u16,
) -> Result<Vec<OsString>, PublicError> {
    let strategy = match config {
        CompiledZapretConfig::Argv(compiled) if compiled.target.is_nfqueue() => &compiled.argv,
        other => {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "the nfqws engine runs from an nfqws argv, but was given a {:?} configuration",
                    other.target()
                ),
            ));
        }
    };
    let mut full = Vec::with_capacity(strategy.len() + 1);
    full.push(OsString::from(format!("--qnum={queue}")));
    full.extend(strategy.iter().cloned());
    Ok(full)
}

/// Render `config` into everything a container exit needs except the files themselves.
///
/// # Errors
///
/// [`ErrorCode::InvalidArgument`] when `config` was compiled for another engine — the container is
/// Linux on every host, so an exit always runs `nfqws`, and a `zapretd` document is not a strategy
/// this path can run.
pub fn plan(config: &CompiledZapretConfig, queue: u16) -> Result<ExitPlan, PublicError> {
    let argv = argv_with_queue(config, queue)?;
    Ok(ExitPlan {
        // The engine follows the strategy, not the host (handbook X2): a z1 spec plans an `nfqws`
        // exit, a z2 spec an `nfqws2` one.
        target: config.target(),
        queue,
        argv,
        rule: capture::ruleset(queue, config.window().unwrap_or(&Default::default())),
        assets: config.assets().unwrap_or_default().to_vec(),
        dropped: config.dropped().to_vec(),
    })
}

/// Write `plan` into `dir`, reading the asset bytes from `assets_dir` (the content-addressed store).
///
/// The layout is documented at [`ARGV_FILE`], [`RULE_FILE`], [`SINGBOX_FILE`] and [`ASSETS_DIR`].
///
/// # Why the network is a parameter and not a constant
///
/// [`ExitNetwork`] is passed in rather than defaulted here because the resolver is a *policy* — a
/// user behind a network that blocks 853 needs a different one — while [`ExitNetwork::default`] is
/// the measured default. A caller that has no opinion passes `&ExitNetwork::default()` and gets the
/// behaviour the verdict established.
///
/// # Reuse is the normal case, so a stale rule is removed rather than left
///
/// `dir` is keyed by the exit's port, not by the strategy, so the same directory is written again
/// when the user switches strategy. [`assets::materialise`] deliberately does not clear its target
/// (a live engine may still be reading it), and that is fine — an engine only opens the names its
/// own configuration lists. A **rule** is different: it is installed by the entrypoint whether or
/// not the current strategy wants one, so a strategy with no window would silently keep the previous
/// strategy's rule and steer packets into a queue nothing feeds. The rule is therefore removed when
/// there is none to write.
///
/// # Errors
///
/// `ZapretIncompatibleField` when a token cannot survive the trip through [`ARGV_FILE`] — see
/// the module docs. [`ErrorCode::IoError`] when a file cannot be written, and
/// [`ErrorCode::ZapretAssetMissing`] when the catalog does not hold an asset the strategy references.
pub fn write(
    plan: &ExitPlan,
    network: &ExitNetwork,
    assets_dir: &Path,
    dir: &Path,
) -> Result<ExitBundle, PublicError> {
    let assets_dir_out = dir.join(ASSETS_DIR);
    let argv_path = dir.join(ARGV_FILE);
    let rule_path = dir.join(RULE_FILE);
    let singbox_path = dir.join(SINGBOX_FILE);
    let engine_path = dir.join(ENGINE_FILE);

    check_tokens(plan.argv())?;

    create_dir(dir)?;
    create_dir(&assets_dir_out)?;

    let mut text = String::new();
    for token in plan.argv() {
        text.push_str(&token.to_string_lossy());
        text.push('\n');
    }
    fs::write(&argv_path, text)
        .map_err(|error| io_error("cannot write the exit's command line", &argv_path, &error))?;

    fs::write(&singbox_path, network.singbox_document()).map_err(|error| {
        io_error(
            "cannot write the exit's resolver and listener configuration",
            &singbox_path,
            &error,
        )
    })?;

    // Which engine the entrypoint starts. No trailing newline: the entrypoint reads it with `cat`
    // and a newline would become part of the shell word.
    fs::write(&engine_path, plan.engine_name())
        .map_err(|error| io_error("cannot write the exit's engine name", &engine_path, &error))?;

    let rule = match plan.rule() {
        Some(batch) => {
            fs::write(&rule_path, batch).map_err(|error| {
                io_error("cannot write the exit's capture rule", &rule_path, &error)
            })?;
            Some(rule_path)
        }
        None => {
            // Best effort, and its failure is not reported: "there was no stale rule" and "the stale
            // rule is gone" are the same state, exactly as in `CaptureRule::install`'s pre-teardown.
            let _ = fs::remove_file(&rule_path);
            None
        }
    };

    let materialised = assets::materialise(plan.assets(), assets_dir, &assets_dir_out)?;
    Ok(ExitBundle {
        dir: dir.to_path_buf(),
        argv: argv_path,
        rule,
        singbox: singbox_path,
        assets_dir: assets_dir_out,
        assets: materialised
            .names()
            .into_iter()
            .map(str::to_owned)
            .collect(),
        engine: engine_path,
    })
}

/// Empty `dir`, so that the next [`write`] starts from a clean bundle.
///
/// A bundle directory is keyed by the exit's **port**, so the same directory is reused when the user
/// switches the strategy that exit runs. [`assets::materialise`] deliberately does not clear its
/// target, because a live engine may still be reading it — which is right for a host engine and
/// wrong for an exit, whose container is removed before the new bundle is written. The previous
/// strategy's assets are harmless in themselves (an engine opens only the names its own argv lists)
/// but they are files in a directory a user may inspect, and a stale one there is a worse default
/// than a clean directory.
///
/// A missing directory is success: "there was nothing to clear" and "it is clear" are the same state.
///
/// # Errors
///
/// [`ErrorCode::IoError`] when the directory exists and cannot be removed.
pub fn reset(dir: &Path) -> Result<(), PublicError> {
    match fs::remove_dir_all(dir) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_error(
            "cannot clear the exit's bundle directory",
            dir,
            &error,
        )),
    }
}

/// Refuse a command line the container's entrypoint cannot reproduce.
///
/// [`ARGV_FILE`] is one token per line and the entrypoint reads it that way, so the two things that
/// cannot survive the file are exactly the two refused here: a token holding a line break, which
/// would be read as two tokens, and an empty token, which is an argument no engine has a use for and
/// is always a compiler bug rather than a strategy. Everything else — whitespace, punctuation,
/// quotes, globs, non-ASCII — travels the file verbatim.
///
/// The refusal is not a formality: a mangled argv is precisely the failure that looks like "this
/// strategy does not work on this network", which is the reading ADR-0037 exists to keep out of this
/// subsystem. It is also no longer the end of a sweep — see
/// `neko_control::app::AppService::run_zapret_sweep`, which records the refusal against the strategy
/// and moves on.
fn check_tokens(argv: &[OsString]) -> Result<(), PublicError> {
    for token in argv {
        let text = token.to_string_lossy();
        if text.contains('\n') || text.contains('\r') || text.is_empty() {
            // `ZapretIncompatibleField` rather than `InvalidArgument`: the caller has to be able to
            // tell "this strategy cannot be expressed for this placement" from "you passed a bad
            // argument", because only the first is a fact about the strategy that a sweep should
            // record and walk past (`neko_control::zapret::is_strategy_fault`).
            return Err(PublicError::new(
                ErrorCode::ZapretIncompatibleField,
                "a token in the compiled command line cannot be handed to a container",
            )
            .detail(format!(
                "the entrypoint reads {ARGV_FILE} one token per line, so a token holding a line \
                 break would be read as two (and an empty token as an argument with no meaning); \
                 the offending token is {text:?}"
            )));
        }
    }
    Ok(())
}

fn create_dir(dir: &Path) -> Result<(), PublicError> {
    fs::create_dir_all(dir)
        .map_err(|error| io_error("cannot create the exit directory", dir, &error))
}

fn io_error(message: &str, path: &Path, error: &std::io::Error) -> PublicError {
    PublicError::new(ErrorCode::IoError, message).detail(format!("{}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zapret::{CompiledArgv, CompiledToml};
    use neko_domain::{PortSpec, WindowSpec};

    fn window(tcp: &[&str], udp: &[&str]) -> WindowSpec {
        let ports = |tokens: &[&str]| -> Vec<PortSpec> {
            tokens
                .iter()
                .map(|token| PortSpec::new(*token).expect("a valid port spec"))
                .collect()
        };
        WindowSpec {
            tcp: ports(tcp),
            udp: ports(udp),
            inbound: false,
        }
    }

    fn argv_config(
        argv: &[&str],
        window: WindowSpec,
        assets: Vec<AssetRef>,
    ) -> CompiledZapretConfig {
        CompiledZapretConfig::Argv(CompiledArgv {
            target: CompileTarget::NfqwsArgv,
            argv: argv.iter().map(OsString::from).collect(),
            window,
            assets,
            dropped: Vec::new(),
        })
    }

    fn asset(name: &str, bytes: &[u8]) -> AssetRef {
        use sha2::{Digest, Sha256};
        AssetRef {
            sha256: Sha256::digest(bytes).into(),
            name: name.to_owned(),
            size: u64::try_from(bytes.len()).expect("fits"),
        }
    }

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nekotui-exit-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn network() -> ExitNetwork {
        ExitNetwork::default()
    }

    #[test]
    fn the_queue_flag_is_first_and_the_strategy_follows_it_untouched() {
        // The same contract `NfqwsEngine` relies on, asserted here as well because this is now the
        // function both callers go through: a `--qnum` that moved behind the first profile would
        // make `nfqws` read it as a profile flag.
        let config = argv_config(
            &["--filter-tcp=443", "--new"],
            WindowSpec::default(),
            Vec::new(),
        );
        let argv = argv_with_queue(&config, 200).expect("a command line");
        let rendered: Vec<String> = argv
            .iter()
            .map(|token| token.to_string_lossy().into_owned())
            .collect();
        assert_eq!(rendered, vec!["--qnum=200", "--filter-tcp=443", "--new"]);
    }

    #[test]
    fn a_configuration_for_another_engine_is_refused_by_both_entry_points() {
        for config in [
            CompiledZapretConfig::Argv(CompiledArgv {
                target: CompileTarget::WinwsArgv,
                argv: vec![OsString::from("--wf-tcp=443")],
                window: WindowSpec::default(),
                assets: Vec::new(),
                dropped: Vec::new(),
            }),
            CompiledZapretConfig::Toml(CompiledToml {
                toml: String::new(),
                assets: Vec::new(),
                dropped: Vec::new(),
            }),
        ] {
            let error = argv_with_queue(&config, 200).expect_err("wrong engine");
            assert_eq!(error.code, ErrorCode::InvalidArgument);
            let error = plan(&config, 200).expect_err("wrong engine");
            assert_eq!(error.code, ErrorCode::InvalidArgument);
        }
    }

    #[test]
    fn the_plan_carries_the_rule_the_window_and_the_queue() {
        let config = argv_config(
            &["--filter-tcp=443"],
            window(&["443"], &["50000-50100"]),
            Vec::new(),
        );
        let plan = plan(&config, 4321).expect("a plan");
        assert_eq!(plan.queue(), 4321);
        assert_eq!(plan.target(), CompileTarget::NfqwsArgv);
        let rule = plan.rule().expect("the window renders a rule");
        assert!(rule.contains("queue num 4321 bypass"), "{rule}");
        // The batch the container installs is the batch the host would install, including the
        // exclusion that keeps the engine's own injections out of its own queue.
        assert!(rule.contains("meta mark and 0x40000000 == 0"), "{rule}");
        assert!(plan.dropped().is_empty());
    }

    #[test]
    fn a_strategy_without_a_window_plans_no_rule() {
        // Not an error: a strategy with no window is legitimate, and the container installs the rule
        // only if there is one. Reporting it is `ZapretEngineHealth::Degraded`'s job on the host and
        // the recipe's job for an exit.
        let config = argv_config(&["--filter-tcp=443"], WindowSpec::default(), Vec::new());
        let plan = plan(&config, 200).expect("a plan");
        assert!(plan.rule().is_none());
    }

    #[test]
    fn writing_produces_the_three_things_the_container_mounts() {
        let dir = temp_dir("write");
        let store = dir.join("store");
        let bundle_dir = dir.join("exit");
        fs::create_dir_all(&store).expect("the store");
        let bytes = b"1.2.3.4\n";
        let reference = asset("list-general.txt", bytes);
        fs::write(store.join(reference.store_file_name()), bytes).expect("stage the asset");

        let config = argv_config(
            &["--filter-tcp=443", "--hostlist=list-general.txt"],
            window(&["443"], &[]),
            vec![reference],
        );
        let plan = plan(&config, 200).expect("a plan");
        let bundle = write(&plan, &network(), &store, &bundle_dir).expect("a bundle");

        assert_eq!(bundle.dir, bundle_dir);
        assert_eq!(bundle.assets, vec!["list-general.txt".to_owned()]);
        assert_eq!(
            fs::read_to_string(&bundle.argv).expect("read the argv"),
            "--qnum=200\n--filter-tcp=443\n--hostlist=list-general.txt\n"
        );
        assert_eq!(bundle.tokens(), 3);
        // The engine file is written for z1 too, so the container has one format to read.
        assert_eq!(
            fs::read_to_string(&bundle.engine).expect("read the engine file"),
            "nfqws"
        );
        assert_eq!(plan.engine_name(), "nfqws");
        let rule = bundle.rule.expect("a rule");
        assert!(
            fs::read_to_string(rule)
                .expect("read the rule")
                .contains("queue num 200")
        );
        // The engine's working directory holds exactly the name the strategy asked for.
        assert_eq!(
            fs::read_to_string(bundle.assets_dir.join("list-general.txt")).expect("read the asset"),
            "1.2.3.4\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_zapret2_plan_names_nfqws2_in_the_engine_file() {
        use neko_domain::{
            EngineFamily, FilterSet, Nfqws2Call, Nfqws2Profile, Nfqws2Program, Nfqws2Step, Proto,
            ZapretStrategyId, ZapretStrategySpec,
        };
        let spec = ZapretStrategySpec {
            id: ZapretStrategyId::new(),
            name: "flowseal-z2".to_owned(),
            description: None,
            window: window(&["443"], &[]),
            profiles: Vec::new(),
            hostlists: Vec::new(),
            payloads: Vec::new(),
            provenance: neko_domain::StrategyProvenance::Manual,
            engine_compat: Vec::new(),
            engine: EngineFamily::Nfqws2,
            nfqws2: Some(Nfqws2Program {
                lua: Vec::new(),
                globals: Vec::new(),
                blobs: Vec::new(),
                profiles: vec![Nfqws2Profile {
                    name: "tcp443".to_owned(),
                    filter: FilterSet {
                        proto: Proto::Tcp,
                        ports: vec![neko_domain::PortSpec::new("443").expect("port")],
                        l3: None,
                        l7: Vec::new(),
                        hostlist: Vec::new(),
                        hostlist_exclude: Vec::new(),
                        hostlist_domains: Vec::new(),
                        hostlist_exclude_domains: Vec::new(),
                        ipset: Vec::new(),
                        ipset_exclude: Vec::new(),
                    },
                    steps: vec![Nfqws2Step::Desync {
                        call: Nfqws2Call {
                            func: "multisplit".to_owned(),
                            args: Vec::new(),
                        },
                    }],
                }],
            }),
            ir_schema_version: neko_domain::IR_SCHEMA_VERSION,
        };
        let config =
            crate::zapret::compile(&spec, CompileTarget::Nfqws2Argv).expect("compile the z2 spec");
        let plan = plan(&config, 200).expect("a plan");
        assert_eq!(plan.target(), CompileTarget::Nfqws2Argv);
        assert_eq!(plan.engine_name(), "nfqws2");
        // `--qnum` precedes the strategy's own tokens — the `--qnum`-first contract.
        assert_eq!(
            plan.argv()[0].to_string_lossy(),
            "--qnum=200",
            "the queue flag is added in exactly one place"
        );
        assert!(
            plan.argv()
                .iter()
                .any(|token| token.to_string_lossy() == "--lua-desync=multisplit"),
            "the compiled program is the strategy's argv"
        );
        let dir = temp_dir("engine-z2");
        let bundle = write(&plan, &network(), &dir, &dir.join("exit")).expect("a bundle");
        assert_eq!(
            fs::read_to_string(&bundle.engine).expect("read the engine file"),
            "nfqws2"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rewriting_a_directory_with_a_windowless_strategy_removes_the_stale_rule() {
        // The bundle directory is keyed by port, not by strategy, so the same directory is written
        // again when the user switches strategy. The entrypoint installs `rule.nft` whether or not
        // the current strategy wants one, so a leftover rule would steer packets into a queue the
        // new engine never binds.
        let dir = temp_dir("stale-rule");
        let store = dir.join("store");
        let bundle_dir = dir.join("exit");
        fs::create_dir_all(&store).expect("the store");

        let with_window = argv_config(&["--filter-tcp=443"], window(&["443"], &[]), Vec::new());
        let bundle = write(
            &plan(&with_window, 200).expect("a plan"),
            &network(),
            &store,
            &bundle_dir,
        )
        .expect("a bundle");
        assert!(bundle.rule.is_some());
        assert!(bundle_dir.join(RULE_FILE).exists());

        let without = argv_config(&["--filter-tcp=443"], WindowSpec::default(), Vec::new());
        let bundle = write(
            &plan(&without, 200).expect("a plan"),
            &network(),
            &store,
            &bundle_dir,
        )
        .expect("a bundle");
        assert!(bundle.rule.is_none());
        assert!(
            !bundle_dir.join(RULE_FILE).exists(),
            "the previous strategy's rule is gone"
        );
        // And the rule's absence is what the entrypoint will see, so the exit is not steering.
        assert!(fs::read_to_string(bundle_dir.join(ARGV_FILE)).is_ok());
        let _ = fs::remove_dir_all(&dir);
    }

    /// The file is one token per line, so a line break is the one byte a token cannot hold — and an
    /// empty token is the one shape that has no meaning.
    #[test]
    fn only_a_line_break_or_an_empty_token_is_refused() {
        let dir = temp_dir("line-break");
        let config = argv_config(
            &["--hostlist=list\ngeneral.txt"],
            window(&["443"], &[]),
            Vec::new(),
        );
        let exit_plan = plan(&config, 200).expect("a plan");
        let error =
            write(&exit_plan, &network(), &dir, &dir.join("exit")).expect_err("must refuse");
        assert_eq!(error.code, ErrorCode::ZapretIncompatibleField);
        assert!(
            error
                .detail
                .unwrap_or_default()
                .contains("list\\ngeneral.txt")
        );
        assert!(!dir.join("exit").exists(), "nothing was written");
        let _ = fs::remove_dir_all(&dir);

        let dir = temp_dir("empty-token");
        let config = argv_config(&["--filter-tcp=443", ""], window(&["443"], &[]), Vec::new());
        let exit_plan = plan(&config, 200).expect("a plan");
        let error =
            write(&exit_plan, &network(), &dir, &dir.join("exit")).expect_err("must refuse");
        assert_eq!(error.code, ErrorCode::ZapretIncompatibleField);
        assert!(!dir.join("exit").exists(), "nothing was written");
        let _ = fs::remove_dir_all(&dir);
    }

    /// Everything else reaches the file verbatim, which is what the entrypoint's line-oriented read
    /// makes possible. The token with a space is the case that used to be refused — and refusing it
    /// made two shipped zapret2 presets unrunnable, because ZapretGUI names its profiles in prose.
    #[test]
    fn a_token_holding_whitespace_quotes_or_a_glob_is_written_verbatim() {
        let dir = temp_dir("verbatim");
        let tokens = [
            "--name=vse-sayty-aypi",
            "--name=a label with spaces",
            "--hostlist=*.txt",
            "--lua-desync=hostfakesplit:host=a\"b'c",
            "--ipset=a$b`c`",
        ];
        let config = argv_config(&tokens, window(&["443"], &[]), Vec::new());
        let plan = plan(&config, 200).expect("a plan");
        let bundle = write(&plan, &network(), &dir, &dir.join("exit")).expect("a bundle");
        let written = fs::read_to_string(&bundle.argv).expect("read the command line");
        let lines = written.lines().collect::<Vec<_>>();
        // `--qnum` is added by the planner and leads, exactly as it does for every other bundle.
        let expected = std::iter::once("--qnum=200")
            .chain(tokens)
            .collect::<Vec<_>>();
        assert_eq!(lines, expected, "one token per line, byte for byte");
        // And the file is newline-terminated, so the entrypoint's `read` loop ends on a clean EOF
        // rather than on a partial line it would have to special-case.
        assert!(written.ends_with('\n'));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_asset_is_reported_rather_than_written_around() {
        // The same rule the host engine follows: the strategy says it needs those bytes, and running
        // it without them would produce an exit that is up and not doing what the user asked.
        let dir = temp_dir("missing-asset");
        let store = dir.join("store");
        fs::create_dir_all(&store).expect("the store");
        let config = argv_config(
            &["--hostlist=list-general.txt"],
            WindowSpec::default(),
            vec![asset("list-general.txt", b"1.2.3.4\n")],
        );
        let plan = plan(&config, 200).expect("a plan");
        let error = write(&plan, &network(), &store, &dir.join("exit")).expect_err("must refuse");
        assert_eq!(error.code, ErrorCode::ZapretAssetMissing);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_pool_span_is_the_aux_block_and_has_no_base_of_its_own() {
        // The contract (ADR-0047): an exit publishes on an *auxiliary* port, not on a range of its
        // own. The base lives in `neko_domain::ports` now, so this module states only the span — and
        // it derives it from the block rather than repeating the number, which is what lets a
        // configured base (3055, say) move both the AUX listeners and the exits together.
        use neko_domain::ports;
        assert_eq!(HOST_PORT_SPAN, ports::AUX_SPAN);
        assert_eq!(HOST_PORT_SPAN + 1, ports::AUX_SLOTS);
        // The first AUX slot is one above the base, never the Primary's port.
        assert_eq!(
            ports::first_aux_port(ports::DEFAULT_BASE_PORT),
            ports::DEFAULT_BASE_PORT + 1
        );
        // The container's own listener stays far below the pool: it is inside the netns and must
        // never be mistaken for a port a client can dial.
        assert!(
            CONTAINER_SOCKS_PORT < ports::first_aux_port(ports::DEFAULT_BASE_PORT),
            "the container's own listener must sit below every AUX slot"
        );
        // A base at the top of the range still yields a block that does not wrap: the last derived
        // port of the largest usable base is `u16::MAX` itself, and it belongs to the third-level run
        // above the AUX run. See `neko_domain::ports::MAX_BASE_PORT`.
        assert!(ports::last_aux_port(ports::MAX_BASE_PORT) < u16::MAX);
        assert_eq!(ports::last_mega_port(ports::MAX_BASE_PORT), u16::MAX);
        // And an exit is still allocated strictly from the AUX run.
        assert!(ports::is_aux_port(
            ports::MAX_BASE_PORT,
            ports::last_aux_port(ports::MAX_BASE_PORT)
        ));
    }

    #[test]
    fn the_container_name_is_the_prefix_and_the_published_port() {
        // The port in the name is what makes `exit down 2081` expressible at all, and the prefix is
        // what makes an exit recognisable in a `docker ps` a user ran themselves.
        assert_eq!(container_name(2081), "nekotui-zapret-exit-2081");
        assert!(container_name(2081).starts_with(NAME_PREFIX));
    }

    #[test]
    fn the_singbox_document_resolves_over_tls_outside_the_capture_window() {
        // The measured decision from the verdict's §5: the carrier's resolver answers NXDOMAIN for
        // the names an exit exists to unblock, and `nfqws` does not handle DNS at all, so an exit
        // that inherited it could not reach the resource however well the desync worked.
        let document = ExitNetwork::default().singbox_document();
        let parsed: serde_json::Value =
            serde_json::from_str(&document).expect("the document is valid JSON");
        assert_eq!(parsed["dns"]["servers"][0]["type"], "tls");
        assert_eq!(parsed["dns"]["servers"][0]["server_port"], 853);
        assert_eq!(parsed["dns"]["final"], "resolver");
        assert_eq!(parsed["inbounds"][0]["listen_port"], CONTAINER_SOCKS_PORT);
        assert_eq!(parsed["inbounds"][0]["type"], "socks");
        assert_eq!(parsed["outbounds"][0]["domain_resolver"], "resolver");
        // The accounting source (`ADR-0208`): the container's own sing-box is the only process that
        // sees every byte, and the product reads the same Clash endpoints it reads for its own.
        assert_eq!(
            parsed["experimental"]["clash_api"]["external_controller"],
            format!("0.0.0.0:{CONTAINER_CONTROLLER_PORT}")
        );
        // The capture window is the set Flowseal's scripts filter on — 80/443/2053 and their
        // neighbours. A resolver on one of those would have its own lookup desynchronised, and the
        // lookup has to succeed before there is anything to desynchronise.
        const CAPTURE_WINDOW: [u16; 3] = [80, 443, 2053];
        let resolver_port = parsed["dns"]["servers"][0]["server_port"]
            .as_u64()
            .expect("a port");
        assert!(
            !CAPTURE_WINDOW.contains(&(resolver_port as u16)),
            "the resolver must not be inside the capture window"
        );
    }

    #[test]
    fn a_custom_network_is_what_the_document_renders() {
        // The resolver is policy, not a constant: a network that blocks 853 needs another one, and
        // the caller that chose it must be the one that shows up in the file.
        let network = ExitNetwork {
            socks_port: 1081,
            resolver: "9.9.9.9".to_owned(),
            resolver_port: 8853,
        };
        let parsed: serde_json::Value =
            serde_json::from_str(&network.singbox_document()).expect("valid JSON");
        assert_eq!(parsed["dns"]["servers"][0]["server"], "9.9.9.9");
        assert_eq!(parsed["dns"]["servers"][0]["server_port"], 8853);
        assert_eq!(parsed["inbounds"][0]["listen_port"], 1081);
    }

    #[test]
    fn writing_produces_the_container_document_beside_the_bundle() {
        let dir = temp_dir("singbox");
        let store = dir.join("store");
        let bundle_dir = dir.join("exit");
        fs::create_dir_all(&store).expect("the store");
        let config = argv_config(&["--filter-tcp=443"], WindowSpec::default(), Vec::new());
        let plan = plan(&config, 200).expect("a plan");
        let bundle = write(&plan, &network(), &store, &bundle_dir).expect("a bundle");
        let written = fs::read_to_string(&bundle.singbox).expect("read the document");
        assert_eq!(written, network().singbox_document());
        assert_eq!(bundle.singbox.file_name().unwrap(), SINGBOX_FILE);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn records_are_parsed_from_the_listing_and_unknown_rows_are_skipped() {
        let listing = "\
nekotui-zapret-exit-2081\t2081\tgeneral-alt9\t200\t1\ttransport\tnfqws\t49152\tUp 2 minutes
nekotui-zapret-exit-2082\t2082\tgeneral-alt11\t200\t0\tprobe\tnfqws2\t49153\tExited (1) 3 seconds ago
";
        let records = parse_records(listing);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].name, "nekotui-zapret-exit-2081");
        assert_eq!(records[0].host_port, Some(2081));
        assert_eq!(records[0].strategy.as_deref(), Some("general-alt9"));
        // The engine is read beside the strategy, and it is what makes the pair an identity: two
        // containers may carry one strategy name (`ADR-0086`).
        assert_eq!(records[0].engine, Some(EngineFamily::Nfqws1));
        assert_eq!(records[1].engine, Some(EngineFamily::Nfqws2));
        assert_eq!(records[0].queue, Some(200));
        // The accounting API's host port, read from its own label rather than inferred from the
        // channel's — it is a different mapping and may be any free loopback port (`ADR-0208`).
        assert_eq!(records[0].controller_port, Some(49152));
        assert_eq!(records[1].controller_port, Some(49153));
        assert!(
            records[0].share_lan,
            "the `1` label means published on the LAN"
        );
        assert!(
            records[0].is_transport(),
            "a `transport` label is a channel a user can route through"
        );
        assert!(records[0].is_running());
        // `Exited (1)` is not `Up`, and the exit that is not up is not steering anything.
        assert!(!records[1].is_running());
        assert!(!records[1].share_lan, "`0` is loopback-only");
        // The role survives the round trip even for a container that is not up: a test's instrument
        // is a probe whether or not it happens to be running, and the list has to say so.
        assert!(
            records[1].role.is_probe(),
            "a `probe` label is a test's instrument"
        );
        assert!(!records[1].is_transport());
    }

    #[test]
    fn a_container_without_the_labels_is_reported_without_them() {
        // A container this product did not start must not acquire a port or a strategy by being
        // parsed: `None` is the honest answer, and it is what keeps `exit down --all` from claiming
        // it.
        let records = parse_records("nekotui-zapret-exit-2081\t\t\t\t\t\t\t\tUp 1 second\n");
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].host_port, None);
        assert_eq!(records[0].strategy, None);
        // Left `None` rather than assumed, which is the whole point: a container with no engine
        // label must not be *matched* as the one a caller had in mind.
        assert_eq!(records[0].engine, None);
        assert_eq!(records[0].queue, None);
        // No controller label is "not accounted", not a guessed port: an exit started by a build
        // before the API existed keeps running and is simply invisible to the graph.
        assert_eq!(records[0].controller_port, None);
        assert!(!records[0].share_lan, "no label is loopback-only");
        // A missing role reads as the channel, which is the conservative direction: an older
        // container is one a user started, not one a measurement started.
        assert!(records[0].is_transport(), "no role label is a channel");
        assert!(records[0].is_running());
    }

    #[test]
    fn an_empty_or_blank_listing_yields_no_records() {
        assert!(parse_records("").is_empty());
        assert!(parse_records("\n \n").is_empty());
    }

    #[test]
    fn reset_clears_a_previous_strategy_and_forgives_a_missing_directory() {
        // The bundle directory is keyed by port, so a strategy switch writes into the same place. A
        // missing directory must be success rather than an error: the first activation on a port has
        // nothing to clear, and reporting that as a failure would make the first `up` refuse.
        let dir = temp_dir("reset");
        let bundle_dir = dir.join("exit");
        assert!(
            reset(&bundle_dir).is_ok(),
            "nothing to clear is not an error"
        );
        let config = argv_config(&["--filter-tcp=443"], WindowSpec::default(), Vec::new());
        let store = dir.join("store");
        fs::create_dir_all(&store).expect("the store");
        let bundle = write(
            &plan(&config, 200).expect("a plan"),
            &network(),
            &store,
            &bundle_dir,
        )
        .expect("a bundle");
        assert!(bundle.argv.exists());
        reset(&bundle_dir).expect("clear");
        assert!(!bundle_dir.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_exits_resolver_is_an_address_so_it_never_needs_the_system_resolver() {
        // The exit resolves through a DoT server named by **address**, not by name, and that is what
        // makes the DNS subsystem's presence or absence irrelevant to it. A name here would have to be
        // resolved by the very resolver the exit is trying to reach, and an exit that inherited the
        // carrier's resolver would inherit the `NXDOMAIN` this whole track exists to get away from —
        // which is why `carrier::run` writes `--dns <spec.resolver>` verbatim rather than letting the
        // runtime choose.
        let network = ExitNetwork::default();
        assert!(
            network.resolver.parse::<std::net::IpAddr>().is_ok(),
            "the resolver must be an address, not a name: {}",
            network.resolver
        );
        // 853 is outside the capture window (80/443/…), so the resolver's own connection is never
        // desynchronised: the lookup has to work *before* anything can be desynchronised.
        assert_eq!(network.resolver_port, 853);
        // The document the container runs names the same server on the same port, so the field and the
        // document cannot drift apart.
        let document = network.singbox_document();
        assert!(
            document.contains(&format!("\"server\": \"{}\"", network.resolver)),
            "{document}"
        );
        assert!(
            document.contains(&format!("\"server_port\": {}", network.resolver_port)),
            "{document}"
        );
    }
}
