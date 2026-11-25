//! The packet-steering rule that feeds the queue `nfqws` binds (handbook §1 п.11, §12.2).
//!
//! **Deprecated as a *host* rule (ADR-0044).** The rule now lives inside the container's network
//! namespace, where [`crate::zapret::exit`] renders it into the batch the entrypoint applies — so
//! nothing installs it on the host any more, and "stale rules on the host" has stopped being a state
//! this code can produce. The renderer itself is not deprecated: it is the same function both paths
//! call, and it is the reason the container needs no rule of its own.
//!
//! On Windows the capture window travels inside the engine's own command line (`--wf-tcp`/`--wf-udp`,
//! which `nfq/nfqws.c` declares under `#ifdef __CYGWIN__`). On Linux those flags do not exist: the
//! engine's only window-related flag is `--qnum=<n>`, and the single thing it does with it is
//! `nfq_create_queue` — bind a socket to a queue. Nothing in `nfqws` creates the queue's *feed*.
//!
//! That feed is a firewall rule of the form `... queue num $QNUM bypass`, and this module is its
//! owner. It exists because the compiler's handover would otherwise be a promise nobody keeps:
//! [`crate::zapret::CompiledArgv::window`] carries the window out of the compiler, and this module
//! turns it into a rule the kernel will honour.
//!
//! # The rule is a table we own, so removal is one statement
//!
//! The whole capture lives in the table [`TABLE`], created and destroyed as a unit. Two reasons,
//! and the first is not style:
//!
//! * The table name is **not** `zapret`. zapret's own installer owns a table of that name, and an
//!   activation that started with `delete table inet zapret` would silently dismantle a working
//!   zapret installation that happens to share the host.
//! * Removal is `delete table`, not a replay of the creation script in reverse. §12.2 records that
//!   MVP does not keep a per-rule nft manifest and relies on removing what it owns wholesale; a
//!   table is the only granularity at which that is provably complete, because a rule shape added in
//!   a later version cannot be left behind by a teardown that never names rules.
//!
//! # Every rule bypasses
//!
//! `bypass` is load-bearing and is why [`ruleset`]'s output is asserted word by word. Without it, a
//! packet that arrives while no process holds the queue is **dropped** by the kernel. The queue is
//! held by a child process that is started, restarted and killed by this crate, so the window in
//! which nobody holds it is not hypothetical — it is every activation and every stop. With `bypass`,
//! that window is "the strategy is not filtering yet", which is what the user asked for; without it,
//! it is "the network is down", which is not.
//!
//! # The direction is a property of the strategy, not of this module
//!
//! The default rule hooks `postrouting` and matches `dport`, so it steers the packets *this host
//! sends*. zapret's own Linux scripts do the same by default (`NFQWS_TCP_PKT_IN`/`NFQWS_UDP_PKT_IN`
//! default to `0` in `config.default`): the classic desync techniques act on the client's handshake,
//! and steering inbound traffic would push every server→client packet through a userspace process for
//! no benefit.
//!
//! That default is not a law, and a strategy can ask for the other half: `--in-range=<r>` with
//! anything but the literal `x` makes a step run on inbound packets, and nfqws only ever sees the
//! packets a rule hands it. So the window carries [`WindowSpec::inbound`], and when it is set this
//! module renders a second chain (`input`, hook priority −150 — upstream's `input_hook`) with a rule
//! matching `sport`. Both halves feed the same queue: one engine, one queue number, two directions.
//!
//! The measured reason this had to exist is the vendored `bobr` strategy's idle watchdog. `stall_arm`
//! starts a timer on the outgoing `ClientHello` and `stall_progress` cancels it on inbound bytes; with
//! the inbound rule missing the timer is never cancelled, and every healthy connection is reset three
//! seconds in. A strategy that is *installed* and actively harmful is worse than one that is missing,
//! which is why the direction lives in the IR rather than in a comment here.
//!
//! The flag is derived once, by the preset parser, from the `--in-range` the author wrote; this
//! module only reads it. See [`WindowSpec::inbound`] for why one bit and not two port sets.
//!
//! # The engine's own injections are excluded, or the rule feeds itself
//!
//! `nfqws` builds its desynchronising packets itself and sends them with a raw socket, and it marks
//! every one of them with [`DESYNC_MARK`] before it does (`--dpi-desync-fwmark`, default
//! `0x40000000`). Those packets are locally generated and leave through the same `postrouting` hook
//! as everything else, so a rule that matches only on `dport` hands the engine's own fakes back to
//! the engine. zapret's own rules exclude the mark for exactly this reason —
//! `nft add rule … meta mark and 0x40000000 == 0 tcp dport … queue num 200 bypass`
//! (`docs/nftables.txt`, `common/nft.sh`'s `nft_mark_filter`), and the iptables equivalent is
//! `-m mark ! --mark 0x40000000/0x40000000`.
//!
//! Our rule did **not**, which is a latent recursion: the first fake would re-enter the queue, be
//! desynchronised again, and so on. It is fixed here rather than with the container work, because
//! the rule is the same rule inside the container — the container does not make the clause
//! unnecessary, it makes the blast radius smaller.
//!
//! The clause and the flag are one decision, so [`DESYNC_MARK`] is the single place the value lives
//! and `the_engine_is_never_told_to_use_a_different_fwmark` in the compiler's tests fails if the
//! argv ever starts overriding it.

use neko_domain::{ErrorCode, PublicError, WindowSpec};
use std::path::Path;
#[cfg(target_os = "linux")]
use std::path::PathBuf;

/// The nftables table every rule in this module lives in.
///
/// Deliberately not `zapret`: see the module docs.
pub const TABLE: &str = "nekotui-zapret";

/// The fwmark bit `nfqws` sets on the packets it injects, and which every rule here must therefore
/// exclude.
///
/// Transcribed from upstream, where it is a default rather than a constant we choose:
/// `DPI_DESYNC_FWMARK_DEFAULT` in `nfq/desync.h` is `0x40000000`, and `config.default` sets
/// `DESYNC_MARK=0x40000000`. `nfqws` refuses a zero `--dpi-desync-fwmark`, so the value is always
/// set to *something*; the compiler never passes the flag, so in this project it is always this.
///
/// If that ever stops being true, the rule and the engine disagree and the recursion in the module
/// docs comes back — which is what the compiler test named above is for.
pub const DESYNC_MARK: u32 = 0x4000_0000;

/// The chain the outbound rule is attached to. Named `output` rather than after the netfilter hook
/// (`postrouting`) so that a reader of `nft list table inet nekotui-zapret` sees what it steers.
const OUTPUT_CHAIN: &str = "output";

/// The chain the inbound rule is attached to, when a strategy asks for one.
///
/// See [`ruleset`]'s `inbound` parameter for what "asks" means and why the chain exists at all.
const INPUT_CHAIN: &str = "input";

/// The hook priority, copied from zapret's `postrouting_hook` (`common/nft.sh`).
///
/// `99` runs the rule after the default `filter` priority (`0`), which is where zapret puts its own
/// nfqws rule in the non-postnat mode. Matching it means a host that also runs zapret's scripts
/// steers the same packets in the same order.
const HOOK_PRIORITY: i32 = 99;

/// The hook priority of the inbound chain: upstream's `input_hook` (`common/nft.sh`).
///
/// Negative, so it runs **before** `filter`. That is upstream's choice and it matters for the same
/// reason as the outbound priority: a firewall that drops the packet at priority 0 would otherwise
/// hide it from the queue, and a strategy that repairs the flow could never see the flow.
const INPUT_HOOK_PRIORITY: i32 = -150;

/// The rule comment, so that `nft list ruleset` on a host where something is misbehaving names us.
const COMMENT: &str = "nekotui zapret capture";

/// The nftables batch that feeds `queue` from `window`, or `None` when there is nothing to steer.
///
/// `None` for an empty window is not a shortcut: a batch with a table and a chain but no rule would
/// make the engine look configured while nothing reached it, and returning `Some("")` would invite a
/// caller to install that empty table anyway. The caller is expected to treat `None` as the
/// degenerate case it is — see [`crate::zapret::assets`] for the other half of "the strategy cannot
/// do anything" and `NfqwsEngine`'s degraded health for how it is reported.
///
/// The output is a complete `nft -f -` batch: it creates the table and the chain as well as the
/// rules, so it is valid against a host where no earlier activation ever ran.
///
/// # Why the port tokens need no escaping
///
/// They are interpolated into an nft *set literal* (`{ 443, 1000-2000 }`), which is a context where
/// `;`, `"` or a newline would change the meaning of the batch. They cannot contain any of those:
/// [`neko_domain::PortSpec`] is a newtype whose only constructor and whose `Deserialize` both run
/// `is_valid_port_spec`, so a token is `[0-9]{1,5}` or `[0-9]{1,5}-[0-9]{1,5}` by construction.
/// This function therefore does not escape, and instead depends on that invariant — which is why
/// the invariant is enforced at the type rather than at the parse site.
#[must_use]
pub fn ruleset(queue: u16, window: &WindowSpec) -> Option<String> {
    if window.is_empty() {
        return None;
    }
    // Assembled as lines and joined rather than appended one at a time: a batch is a list of
    // statements, and building it as a list keeps the statement order visible in one place.
    let mut lines = vec![
        format!("add table inet {TABLE}"),
        format!(
            "add chain inet {TABLE} {OUTPUT_CHAIN} {{ type filter hook postrouting priority {HOOK_PRIORITY}; }}"
        ),
    ];
    if !window.tcp.is_empty() {
        lines.push(rule(
            queue,
            Direction::Outbound,
            "tcp",
            &port_set(&window.tcp),
        ));
    }
    if !window.udp.is_empty() {
        lines.push(rule(
            queue,
            Direction::Outbound,
            "udp",
            &port_set(&window.udp),
        ));
    }
    // The inbound half, when the strategy asked for it. Its chain is declared after the outbound
    // rules for readability only — nft resolves a chain reference within one batch regardless of
    // order — but the *table* has to come first, and it does.
    if window.inbound {
        lines.push(format!(
            "add chain inet {TABLE} {INPUT_CHAIN} {{ type filter hook input priority {INPUT_HOOK_PRIORITY}; }}"
        ));
        if !window.tcp.is_empty() {
            lines.push(rule(
                queue,
                Direction::Inbound,
                "tcp",
                &port_set(&window.tcp),
            ));
        }
        if !window.udp.is_empty() {
            lines.push(rule(
                queue,
                Direction::Inbound,
                "udp",
                &port_set(&window.udp),
            ));
        }
    }
    // `nft -f -` accepts a batch with or without a trailing newline; it is added because a missing
    // final newline is the kind of thing that makes a diff of the batch look truncated.
    Some(format!("{}\n", lines.join("\n")))
}

/// The batch that removes everything this module added.
///
/// A whole-table delete, for the reason in the module docs. It fails when the table is absent, which
/// is why the applier treats it as best-effort before an install: "there was nothing to clean" and
/// "the cleanup worked" are the same state.
#[must_use]
pub fn teardown() -> String {
    format!("delete table inet {TABLE}\n")
}

/// Which chain a rule lives in, and therefore which end of the address tuple it matches.
///
/// The two facts are one fact: an outbound rule is in the `postrouting` chain and matches `dport`,
/// an inbound rule is in the `input` chain and matches `sport`. Keeping them in one place is what
/// stops a future rule from matching `dport` in the inbound chain — a rule that would steer nothing,
/// because a packet arriving from the peer has the *server's* port as its source.
#[derive(Clone, Copy)]
enum Direction {
    /// Packets this host sends: `postrouting`, match the destination port.
    Outbound,
    /// Packets arriving from the peer: `input`, match the source port.
    Inbound,
}

impl Direction {
    const fn chain(self) -> &'static str {
        match self {
            Self::Outbound => OUTPUT_CHAIN,
            Self::Inbound => INPUT_CHAIN,
        }
    }

    const fn port_field(self) -> &'static str {
        match self {
            Self::Outbound => "dport",
            Self::Inbound => "sport",
        }
    }
}

/// One steering rule: match the transport's ports on `direction`'s side, hand the packet to `queue`,
/// and let it through untouched when nobody is listening. One line, no trailing newline — the caller
/// joins.
///
/// The `meta mark` clause comes first, matching upstream's clause order
/// (`nft add rule inet ztest post meta mark and 0x40000000 == 0 tcp dport …`), and it is what keeps
/// the engine's own injected packets out of the queue. See the module docs.
///
/// The clause is needed on the inbound rule too, and for a less obvious reason: `nfqws` marks the
/// packets it *sends*, and the RST an idle watchdog fires at our own client is exactly such a packet.
/// It is locally generated, so it leaves through `postrouting` and never reaches `input` — but the
/// clause costs nothing and a rule whose safety does not depend on that reasoning is worth more than
/// the four words it saves.
fn rule(queue: u16, direction: Direction, transport: &str, ports: &str) -> String {
    let field = direction.port_field();
    format!(
        "add rule inet {TABLE} {} meta mark and {DESYNC_MARK:#010X} == 0 {transport} {field} {{ {ports} }} queue num {queue} bypass comment \"{COMMENT}\"",
        direction.chain()
    )
}

/// The window's ports as an nft anonymous-set body.
///
/// A single port renders as `443` and a range as `1000-2000` — both are nft set elements, so the two
/// spellings `PortSpec` accepts need no translation.
fn port_set(ports: &[neko_domain::PortSpec]) -> String {
    ports
        .iter()
        .map(neko_domain::PortSpec::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

/// A capture rule that is currently installed.
///
/// Holding one is the proof that [`TABLE`] exists and steers `queue`, which is what makes removal a
/// matter of dropping this value rather than of reconstructing what was added. There is at most one
/// per process: the table is a single global object, so a second `CaptureRule` would be a second
/// writer of the same table.
///
/// # One type on every platform, like `HostEngine`
///
/// The rule is an nftables rule and nftables is a Linux firewall, so the type is only ever *built*
/// on Linux. It is nevertheless declared everywhere, for the reason `HostEngine` is: the engine that
/// holds it then has one code path instead of a `#[cfg]` through its start/stop state machine, and
/// that state machine — the ordering of staging, steering and spawning, and the cleanup on every
/// failure path — stays compilable and therefore testable on the host the developer is sitting at.
/// On the other platforms [`Self::install`] refuses and names the bootstrap step that will bring a
/// capture mechanism of its own, so no value can exist and nothing downstream consults a flag to
/// find out whether the rule is really there.
#[derive(Debug)]
pub struct CaptureRule {
    queue: u16,
    /// Where the privileged `nft` copy is kept, for [`Self::remove`] to find it again.
    #[cfg(target_os = "linux")]
    runtime_dir: PathBuf,
}

impl CaptureRule {
    /// Install the rule that feeds `queue` from `window`.
    ///
    /// `Ok(None)` means the strategy declared no window, so there is nothing to steer. That is not
    /// an error here — the engine can still be started, and reporting the consequence is the
    /// engine's job, not this module's.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::PermissionDenied`] when the private `nft` copy cannot be granted
    /// `cap_net_admin` and no fallback elevation is available, [`ErrorCode::NotFound`] when the host
    /// has no `nft` at all, and [`ErrorCode::ExternalProcessFailed`] when `nft` rejects the batch —
    /// with `nft`'s own diagnostics in the detail, because a rejected batch is a bug in the renderer
    /// and its message is the only thing that says which line. On a platform whose raw-tier backend
    /// is a later bootstrap step, returns [`ErrorCode::ZapretEngineUnavailable`].
    ///
    /// `unused_async` fires on the platforms where the body below is the refusal, which awaits
    /// nothing. The signature is not this module's to change: installing a rule runs a privileged
    /// process on Linux, and one shape on every platform is the point of declaring the type
    /// everywhere.
    #[allow(clippy::unused_async, clippy::unused_async_trait_impl)]
    pub async fn install(
        queue: u16,
        window: &WindowSpec,
        runtime_dir: &Path,
    ) -> Result<Option<Self>, PublicError> {
        // Each platform's arm is the function's tail expression rather than a `return`, so that the
        // two are visibly the same shape and neither needs a `needless_return` allowance.
        #[cfg(target_os = "linux")]
        {
            let Some(batch) = ruleset(queue, window) else {
                return Ok(None);
            };
            // Best-effort first: a table left behind by a crashed backend is still ours, and the
            // batch below would fail on `add table` if it were still there. An error here is the
            // normal "there was nothing to remove" case, so it is not reported.
            let _ = run(&teardown(), runtime_dir).await;
            run(&batch, runtime_dir).await?;
            Ok(Some(Self {
                queue,
                runtime_dir: runtime_dir.to_path_buf(),
            }))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (queue, window, runtime_dir);
            Err(PublicError::new(
                ErrorCode::ZapretEngineUnavailable,
                "the packet-steering rule is an nftables rule, so this platform's capture mechanism arrives with its own engine",
            )
            .detail(if cfg!(target_os = "macos") {
                "the macOS raw-tier engine (`zapretd`) steers packets with its own pf anchor; see bootstrap step Z4"
            } else if cfg!(windows) {
                "the Windows raw-tier engine (`winws.exe`) steers packets with WinDivert; see bootstrap step Z5"
            } else {
                "no raw-tier engine is planned for this platform"
            }))
        }
    }

    /// The NFQUEUE number this rule steers into.
    #[must_use]
    pub const fn queue(&self) -> u16 {
        self.queue
    }

    /// Remove the table, and with it every rule in it.
    ///
    /// # Errors
    ///
    /// The same three as [`Self::install`]. Unlike the pre-install teardown, a failure here *is*
    /// reported: the caller asked for the machine to be put back the way it was found, and a
    /// silently surviving rule is exactly the "degraded silently" outcome the handbook forbids.
    /// Succeeds trivially on a platform where [`Self::install`] cannot produce a value at all.
    #[allow(clippy::unused_async, clippy::unused_async_trait_impl)]
    pub async fn remove(&self) -> Result<(), PublicError> {
        #[cfg(target_os = "linux")]
        {
            run(&teardown(), &self.runtime_dir).await
        }
        #[cfg(not(target_os = "linux"))]
        {
            Ok(())
        }
    }
}

/// Run one nftables batch through the privileged `nft`, feeding it on stdin.
///
/// The batch goes over stdin rather than through `-f <path>` so that no user-controlled text is ever
/// a file name and no temporary file is left in the runtime directory. It also keeps the privilege
/// story to one shape: [`neko_platform::elevation::zapret_capture_command`] decides *how* `nft` is
/// reached, this function only decides *what* it is told.
#[cfg(target_os = "linux")]
async fn run(batch: &str, runtime_dir: &Path) -> Result<(), PublicError> {
    use neko_platform::elevation;
    use std::process::Stdio;
    use tokio::{io::AsyncWriteExt, process::Command};

    let elevated = elevation::zapret_capture_command(runtime_dir)?;
    let mut command = Command::new(&elevated.program);
    command.args(&elevated.args);
    for (key, value) in &elevated.env {
        command.env(key, value);
    }
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| {
        PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "failed to run the nftables tool",
        )
        .detail(format!("{}: {error}", elevated.program.display()))
    })?;
    if let Some(mut stdin) = child.stdin.take() {
        // Closing stdin is what tells `nft` the batch ended. A failure to write means `nft` died
        // before reading it, and its exit status is then the better error, but a partial batch would
        // otherwise look like a success, so the write is reported rather than ignored.
        stdin.write_all(batch.as_bytes()).await.map_err(|error| {
            PublicError::new(
                ErrorCode::ExternalProcessFailed,
                "failed to send the capture ruleset to nft",
            )
            .detail(error.to_string())
        })?;
        stdin.shutdown().await.map_err(|error| {
            PublicError::new(
                ErrorCode::ExternalProcessFailed,
                "failed to close the capture ruleset",
            )
            .detail(error.to_string())
        })?;
    }
    let output = child.wait_with_output().await.map_err(|error| {
        PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "failed to wait for the nftables tool",
        )
        .detail(error.to_string())
    })?;
    if output.status.success() {
        return Ok(());
    }
    Err(PublicError::new(
        ErrorCode::ExternalProcessFailed,
        "nft rejected the capture ruleset",
    )
    .detail(format!(
        "{}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    )))
}

#[cfg(test)]
mod tests;
