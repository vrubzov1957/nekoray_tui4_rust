//! `nekotui dns …` — the resolver from a shell (`dns-subsystem-decision-v1.md` §D7–D9).
//!
//! # What this is for
//!
//! The TUI's `DNS` control is the ordinary way to use the subsystem. This module is the other two
//! callers the decision document names, and they are different from each other:
//!
//! * **`setup`** is what the ecosystem recipe runs. Its contract is the same one the zapret recipe
//!   has — *prepare and activate nothing* — so it fetches the pinned image, writes the seed config and
//!   creates the directories the container mounts, and it deliberately does not start a container.
//!   See [`neko_control::DnsService::setup`] for why each of those four steps is there.
//! * **`status`**, **`guard --once`** and **`doctor`** are what a boot unit and a person run. They
//!   build a [`DnsService`] over the database alone: no owner lock and no runtime, because a resolver
//!   is not a runtime slot (§D1) and none of these three commands needs one. `guard --once` is the
//!   one that writes, and what it writes is the machine's resolver configuration and a journal row.
//!
//! # Why there is no resident guard here
//!
//! §D8's periodic pass belongs to `nekotuid`, which already has the five-second cadence the pass
//! needs. A CLI that could stay resident would be a second daemon, and the two would race for the same
//! journal row — so `guard` **requires** `--once` rather than defaulting to a loop.
//!
//! # The one thing a runtime-free CLI cannot answer
//!
//! `doctor`'s last line is the tunnel's state, and §D6's whole claim is that the resolver does not
//! depend on it. Reading that state needs a `RuntimeHandle`, which needs a spawned coordinator, which
//! is a large price for a diagnostic. So the report **says** that this process cannot see the tunnel
//! rather than guessing — the TUI, which always has a handle, is where that line is answered.

use anyhow::{Result, bail};
use clap::Subcommand;
use neko_control::{DnsGuardAction, DnsService, DnsSetup};
use neko_domain::DnsSnapshot;
use neko_platform::AppPaths;
use neko_store::DbHandle;

/// The resolver, from a shell.
#[derive(Debug, Subcommand)]
pub(crate) enum DnsAction {
    /// Prepare the ecosystem and **start nothing**: fetch the pinned image by digest, create the
    /// directories the container mounts, and write the seed config.
    ///
    /// Safe to run repeatedly: an image that is already local is not fetched again, and the seed
    /// config is rewritten identically.
    Setup,
    /// Report the resolver's state, its upstreams and the last incident. Changes nothing and asks for
    /// no privilege.
    Status,
    /// Run the guard's **single** pass: put the machine back if it points at a resolver that cannot
    /// serve, and re-arm it if the user wants it and it can.
    ///
    /// `--once` is required. The resident loop is `nekotuid`'s, and a CLI that defaulted to staying
    /// resident would be a second daemon racing it for the same journal row.
    Guard {
        /// Run one pass and exit.
        #[arg(long)]
        once: bool,
    },
    /// Ask every question §7.6 lists and print the answers rather than a verdict.
    ///
    /// The value of this command is telling "the provider is forging answers" apart from "our engine
    /// is down": they look the same in a browser and have opposite fixes.
    Doctor,
}

/// Dispatch one `nekotui dns …`.
pub(crate) async fn run(paths: &AppPaths, action: DnsAction) -> Result<()> {
    // Read-only and writer alike build the service the same way. There is no owner lock to take
    // because the resolver owns no runtime slot, and no runtime handle because a shell command has no
    // coordinator — see the module docs for the one line that costs.
    let service = service(paths)?;
    match action {
        DnsAction::Setup => setup(&service).await,
        DnsAction::Status => status(&service).await,
        DnsAction::Guard { once } => guard(&service, once).await,
        DnsAction::Doctor => doctor(&service).await,
    }
}

/// The service over this installation's database, with no runtime handle.
fn service(paths: &AppPaths) -> Result<DnsService> {
    let db = DbHandle::open(paths.db_file()).map_err(anyhow::Error::msg)?;
    Ok(DnsService::new(paths.clone(), db, None))
}

async fn setup(service: &DnsService) -> Result<()> {
    let setup: DnsSetup = service.setup().await.map_err(anyhow::Error::msg)?;
    println!("dns resolver — prepared, not started");
    println!("  image:      {}", setup.image);
    println!(
        "  fetched:    {}",
        if setup.pulled {
            "yes"
        } else {
            "no (already present)"
        }
    );
    println!(
        "  config:     {} ({} bytes)",
        setup.config_path.display(),
        setup.config_bytes
    );
    println!("  upstreams:  {} seeded", setup.upstreams.len());
    for upstream in &setup.upstreams {
        println!("    {upstream}");
    }
    println!();
    println!(
        "nothing was started. Turn the resolver on with the `DNS` control in the TUI (shift+Z)."
    );
    Ok(())
}

async fn status(service: &DnsService) -> Result<()> {
    let snapshot = service.status().await;
    println!("dns resolver");
    print_snapshot(&snapshot);
    Ok(())
}

async fn guard(service: &DnsService, once: bool) -> Result<()> {
    if !once {
        bail!(
            "`nekotui dns guard` needs --once: the resident loop is nekotuid's, and two of them would \
             race for the same journal row"
        );
    }
    let outcome = service.guard_once().await.map_err(anyhow::Error::msg)?;
    println!("dns guard — one pass");
    println!("  action:     {}", describe_action(outcome.action));
    if let Some(message) = &outcome.snapshot.message {
        println!("  note:       {message}");
    }
    print_snapshot(&outcome.snapshot);
    // The one outcome that is a failure, and it is a failure of the *command* rather than of the
    // pass: `RollbackFailed` means the machine was left pointed at a resolver that cannot serve.
    //
    // It has to reach the exit status, because the caller is a boot unit with no terminal —
    // `systemctl --user status`, `launchctl print` and `schtasks /Query` read a status, not a line of
    // stdout. Every other action is a success and exits zero: `Idle` had nothing to do, `Restarted`
    // and `ReArmed` recovered, and `RolledBack` is the pass doing exactly its job.
    if guard_is_failure(outcome.action) {
        bail!(
            "the system resolver could not be put back; it still points at a resolver that cannot serve"
        );
    }
    Ok(())
}

async fn doctor(service: &DnsService) -> Result<()> {
    let report = service.doctor().await;
    println!("dns doctor");
    println!("  runtime:    {}", report.runtime);
    println!("  plane:      {}", report.runtime_plane);
    println!();
    println!("  resolver");
    print_snapshot(&report.snapshot);
    if report.probes.is_empty() {
        println!();
        println!("  no probes ran: the resolver is not serving, so there was nothing to ask it");
        return Ok(());
    }
    println!();
    println!("  probes");
    for probe in &report.probes {
        println!(
            "    {} {} — {}",
            if probe.ok { "ok  " } else { "FAIL" },
            probe.target,
            probe.verdict
        );
    }
    Ok(())
}

/// The resolver's state as `key: value` lines, the same shape the other CLI reports use.
fn print_snapshot(snapshot: &DnsSnapshot) {
    println!(
        "  state:      {:?} ({})",
        snapshot.state,
        snapshot.state.as_str()
    );
    println!("  backend:    {}", snapshot.backend.as_str());
    println!("  endpoint:   {}", describe_endpoint(snapshot));
    if snapshot.upstreams.is_empty() {
        println!("  upstreams:  none");
    } else {
        println!("  upstreams:  {}", snapshot.upstreams.join(", "));
    }
    if let Some(coverage) = snapshot.coverage {
        println!(
            "  coverage:   {}/{} interface(s){}",
            coverage.applied,
            coverage.total,
            if coverage.is_complete() {
                ""
            } else {
                " — an interface that appeared after the apply is not covered"
            }
        );
    }
    println!(
        "  canary:     {}",
        match (snapshot.checked_at_ms.is_some(), snapshot.canary_ok) {
            (true, true) => "pass".to_owned(),
            (true, false) => "FAIL".to_owned(),
            (false, _) => "not run".to_owned(),
        }
    );
    if let Some(message) = &snapshot.message {
        println!("  message:    {message}");
    }
    if let Some(incident) = &snapshot.last_incident {
        println!(
            "  incident:   {} — {}",
            incident.reason.as_str(),
            incident.detail
        );
    }
}

/// Where the system resolver points, as far as **this command** knows.
///
/// Three cases rather than two, and the third is why this is a function. `endpoint` is `None` both when
/// the machine was read and found not to point at us, and when nothing was read at all — and
/// `checked_at_ms` is the field that tells them apart. The guard's pass is the second case: it decides
/// from the journal and the engine's health and never reads the OS resolver configuration, because it
/// runs on `nekotuid`'s five-second tick.
///
/// Printing "the system resolver is not pointed at us" for that pass is a claim about a machine nobody
/// looked at, and it is the sentence a reader uses to decide whether anything needs doing. Measured on a
/// live machine with the resolver armed: `dns guard --once` said exactly that while `dns status`, two
/// seconds later, said `On` at `192.168.64.2:53` with 5/5 coverage — the same class of defect as the
/// readiness message ADR-0070 was written to fix.
fn describe_endpoint(snapshot: &DnsSnapshot) -> String {
    match (snapshot.endpoint, snapshot.checked_at_ms) {
        (Some(endpoint), _) => endpoint.to_string(),
        (None, Some(_)) => "the system resolver is not pointed at us".to_owned(),
        (None, None) => "not observed by this command".to_owned(),
    }
}

/// What one guard pass did, in words a person can act on.
fn describe_action(action: DnsGuardAction) -> &'static str {
    match action {
        DnsGuardAction::Idle => "nothing to do — the resolver is where the user wants it",
        DnsGuardAction::Restarted => "the resolver container was stopped and was started again",
        DnsGuardAction::RolledBack => {
            "the system resolver was put back: it pointed at a resolver that cannot serve"
        }
        DnsGuardAction::RollbackFailed => {
            "the system resolver SHOULD have been put back and could not be; the claim was kept"
        }
        DnsGuardAction::ReArmed => {
            "the machine was pointed back at the resolver the user asked for"
        }
    }
}

/// Whether a pass left the machine in a state it must not be left in.
///
/// A function rather than an inline comparison because the answer is a contract with the boot units
/// (systemd, launchd, Task Scheduler) and nothing else in the program reads it — see the test below
/// for why it is worth naming.
fn guard_is_failure(action: DnsGuardAction) -> bool {
    action == DnsGuardAction::RollbackFailed
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The exit status of `guard --once`, which is the only thing a boot unit can read.
    ///
    /// Pinned rather than left implicit because it is a contract with three unit files — systemd's
    /// `Type=oneshot`, launchd's last-exit-status and `schtasks /Query` — none of which can see a line
    /// of stdout. `RollbackFailed` is the one outcome where the machine was left pointed at a
    /// resolver that cannot serve, so it is the one that must not report success; every other action
    /// either had nothing to do or recovered.
    #[test]
    fn only_a_failed_rollback_is_a_failed_pass() {
        assert!(guard_is_failure(DnsGuardAction::RollbackFailed));
        for action in [
            DnsGuardAction::Idle,
            DnsGuardAction::Restarted,
            DnsGuardAction::RolledBack,
            DnsGuardAction::ReArmed,
        ] {
            assert!(
                !guard_is_failure(action),
                "{action:?} must not fail the command: it either recovered or had nothing to do"
            );
        }
    }

    /// A snapshot nobody read must not be printed as "the machine is not pointed at us".
    ///
    /// The three cases are the same `Option::None` to a `map_or_else` and three different statements to
    /// a reader: an address, "we looked and it is not us", and "we did not look". The guard's pass is
    /// the third, and it is the one a user runs when the subsystem is not doing what they expect.
    #[test]
    fn an_unobserved_snapshot_does_not_claim_the_machine_is_not_pointed_at_us() {
        let unobserved = DnsSnapshot::default();
        assert!(unobserved.endpoint.is_none());
        assert!(unobserved.checked_at_ms.is_none());
        let sentence = describe_endpoint(&unobserved);
        assert!(
            !sentence.contains("not pointed at us"),
            "a command that did not look must not report what it would have found: {sentence}"
        );
        assert_eq!(sentence, "not observed by this command");

        // Read, and the machine really is not pointed at us.
        let read = DnsSnapshot {
            checked_at_ms: Some(1),
            ..DnsSnapshot::default()
        };
        assert_eq!(
            describe_endpoint(&read),
            "the system resolver is not pointed at us"
        );

        // Read, and it is.
        let pointed = DnsSnapshot {
            endpoint: Some("192.168.64.2:53".parse().expect("addr")),
            checked_at_ms: Some(1),
            ..DnsSnapshot::default()
        };
        assert_eq!(describe_endpoint(&pointed), "192.168.64.2:53");
    }

    /// Every action has words, and the two that look alike do not read alike.
    ///
    /// `RolledBack` and `RollbackFailed` differ by one character in the type and by "the machine is
    /// fine" versus "the machine has no DNS" in the world, so a report that used the same sentence
    /// for both would be worse than no report.
    #[test]
    fn the_two_rollback_actions_are_described_differently() {
        let rolled_back = describe_action(DnsGuardAction::RolledBack);
        let failed = describe_action(DnsGuardAction::RollbackFailed);
        assert_ne!(rolled_back, failed);
        assert!(rolled_back.contains("was put back"));
        assert!(failed.contains("SHOULD"));
        for action in [
            DnsGuardAction::Idle,
            DnsGuardAction::Restarted,
            DnsGuardAction::RolledBack,
            DnsGuardAction::RollbackFailed,
            DnsGuardAction::ReArmed,
        ] {
            assert!(!describe_action(action).is_empty());
        }
    }
}
