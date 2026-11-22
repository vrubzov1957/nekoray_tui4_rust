//! The address this machine reaches the resolver at (ADR-0071).
//!
//! # Why this is a question for the runtime and not a constant
//!
//! The resolver's port is 53 and cannot be anything else, because macOS's `networksetup` and
//! Windows's `Set-DnsClientServerAddress` name an **address** and nothing more — there is no
//! `address:port` in either. So the system resolver must be pointed at something that answers on port
//! 53, and the design's first answer was `127.0.0.1` with the container's port published there.
//!
//! That answer is correct exactly where the container runtime runs **on this machine**, which is
//! Linux and Windows: the daemon is local, it binds the published port itself, and `127.0.0.1:53` is
//! the resolver. It is wrong on macOS, where the runtime is a virtual machine, and the measurement
//! recorded in ADR-0070 says why in three independent pieces:
//!
//! * the runtime's port forwarder runs unprivileged and cannot bind a privileged loopback port, so
//!   `-p 127.0.0.1:53:53` is accepted by the daemon, reported by `docker ps`, and never appears on the
//!   host at all;
//! * macOS's own `mDNSResponder` holds a wildcard listener on port 53, so the address is taken
//!   regardless of privilege;
//! * the forwarder Colima uses by default carries **no UDP**, so even a mapping that existed would
//!   not deliver the query a stub resolver sends.
//!
//! # What replaces it
//!
//! The VM's **own** address. It is a specific address, it is reachable from the host over the
//! host-only network the runtime created, and publishing there involves no port forwarder, no
//! privileged port and no packet filter — measured on macOS 26 with Colima: `-p 192.168.64.2:53:53`
//! answers a `dig` from the host over UDP **and** TCP while nothing appears on the host's own port 53.
//!
//! The address is therefore discovered from the runtime rather than assumed, and the discovery is
//! deliberately narrow: it asks the runtime that is actually in use and falls back to loopback when
//! there is nothing to ask. A fallback that fails is not silent — the readiness wait reports a port
//! that never appeared, which is the ADR-0070 diagnosis, and that diagnosis is still the right one
//! for a runtime this build cannot ask.

use neko_domain::DNS_LOOPBACK;
use std::net::IpAddr;
use std::sync::{OnceLock, RwLock};

/// The answer, remembered for the life of the process.
///
/// `colima status --json` costs about half a second, which is fifty times the `docker inspect` the
/// same status refresh already runs — so a discovery per call would put half a second in front of
/// every status line and every five-second guard pass, for an answer that is a property of a runtime
/// being up rather than of the query. A discovery that fails is **not** remembered, so a runtime that
/// is not up yet is asked again instead of being remembered as absent.
static CACHE: OnceLock<RwLock<Option<IpAddr>>> = OnceLock::new();

/// The cache, created on first use.
fn cache() -> &'static RwLock<Option<IpAddr>> {
    CACHE.get_or_init(|| RwLock::new(None))
}

/// Forget the remembered address, so the next [`publish_address`] asks the runtime again.
///
/// Called at the start of a transaction **that publishes** — `DnsService::enable` and
/// `DnsService::guard_once`. Those are the two moments a fresh answer matters: an enable is about to
/// create a port mapping, and a boot pass runs exactly when the container runtime may have come back
/// with a different address. A disable is deliberately not one of them: it publishes nothing and
/// interprets no observation, so it never asks where the resolver is.
///
/// It is a caller's act rather than something [`publish_address`] does for itself, because the cost is
/// a process spawn and the benefit is only real at those two moments — a status refresh that re-asked
/// would pay half a second per frame to learn something that had not changed.
///
/// A poisoned lock is treated as "no memory": the worst case is one extra spawn, and panicking inside
/// a status refresh would be far worse than that.
pub fn forget() {
    if let Ok(mut remembered) = cache().write() {
        *remembered = None;
    }
}

/// The address the resolver's port must be published on so that this machine can reach it.
///
/// Loopback wherever the container runtime binds the port on this machine, and the runtime's own
/// address where the runtime is a virtual machine. See the module docs for why the two are different
/// and ADR-0071 for the measurement.
pub async fn publish_address() -> IpAddr {
    if let Some(remembered) = cache().read().ok().and_then(|value| *value) {
        return remembered;
    }
    let discovered = discover().await;
    if let Some(address) = discovered
        && let Ok(mut remembered) = cache().write()
    {
        *remembered = Some(address);
    }
    // Loopback rather than an error: a runtime this build cannot ask is a runtime whose mapping will
    // not appear, and that is a failure the readiness wait names precisely (ADR-0070) — turning it
    // into a hard error here would refuse to start a resolver on a platform where loopback is right.
    discovered.unwrap_or(DNS_LOOPBACK)
}

/// Ask the container runtime where its own address is, on the platform where that is a question.
async fn discover() -> Option<IpAddr> {
    #[cfg(target_os = "macos")]
    {
        macos_runtime_address().await
    }
    // Everywhere else the runtime is local and the published port is on loopback, so there is nothing
    // to ask. Spelled as a block rather than a `cfg` on the function so that the module's public
    // surface is the same on every platform this builds on.
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// The program names tried, in order.
///
/// `colima` first, because a machine that has it on `PATH` is the ordinary case; the two Homebrew
/// prefixes after it, because a process launched from a desktop environment does not inherit a
/// login shell's `PATH` — and a discovery that gave up there would be the difference between a
/// working subsystem and a misleading diagnosis on the one platform this exists for.
#[cfg(target_os = "macos")]
const COLIMA_CANDIDATES: [&str; 3] = [
    "colima",
    "/opt/homebrew/bin/colima",
    "/usr/local/bin/colima",
];

/// The address of the running Colima VM, if this machine has one.
///
/// Every failure is `None` and none of them is reported: no Colima installed, Colima not running, a
/// Colima that answers with something that is not a usable address. Each is a machine where the
/// loopback answer is the one to fall back to, and the caller's diagnosis covers the rest.
#[cfg(target_os = "macos")]
async fn macos_runtime_address() -> Option<IpAddr> {
    for program in COLIMA_CANDIDATES {
        // `output()` and not `status()`: stdout and stderr are captured, so nothing this child writes
        // can reach the TUI's terminal (ADR-0057). A missing program is an `Err` from `output()` and
        // the next candidate is tried.
        let Ok(output) = tokio::process::Command::new(program)
            .args(["status", "--json"])
            .output()
            .await
        else {
            continue;
        };
        if output.status.success()
            && let Some(address) = parse_colima_status(&String::from_utf8_lossy(&output.stdout))
        {
            return Some(address);
        }
        // `status` is profile-aware and can refuse while the profile is still coming up, while
        // `list` already knows the running VM's address. The second question is what keeps a booting
        // Colima from being read as "no VM" and the resolver from falling back to loopback — the
        // fallback that the macOS port conflict then makes impossible to publish (ADR-0071/0222).
        let Ok(output) = tokio::process::Command::new(program)
            .args(["list", "--json"])
            .output()
            .await
        else {
            continue;
        };
        if output.status.success()
            && let Some(address) = parse_colima_list(&String::from_utf8_lossy(&output.stdout))
        {
            return Some(address);
        }
    }
    None
}

/// The first running profile's `address` from `colima list --json`, when it is usable.
///
/// `colima list --json` prints one object per profile (newline-delimited), not an array, and a
/// stopped profile carries no address. The first running entry is the one a bare `colima status`
/// would name on a machine with one profile; with several, any running VM address that is reachable
/// is a better answer than loopback, which cannot publish on macOS (ADR-0071).
#[must_use]
pub fn parse_colima_list(json: &str) -> Option<IpAddr> {
    json.lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line.trim()).ok())
        .filter(|value| value.get("status").and_then(|s| s.as_str()) == Some("Running"))
        .find_map(|value| {
            let address: IpAddr = value.get("address")?.as_str()?.trim().parse().ok()?;
            neko_domain::is_publishable_endpoint(address).then_some(address)
        })
}

/// The `ip_address` field of `colima status --json`, when it names a usable address.
///
/// Pure and total, so the ways this can fail are testable without a runtime: a runtime that is not
/// Colima, a Colima that reports something that is not an address, and a Colima that reports a
/// wildcard — which is refused by the same policy that refuses it in a port mapping, because an
/// address this machine cannot reach a VM at is not one to publish a resolver on.
#[must_use]
pub fn parse_colima_status(json: &str) -> Option<IpAddr> {
    // From the first `{`: a runtime that prints a log line before its JSON is still readable, and
    // searching for the object is cheaper than making the caller strip what it cannot control.
    let start = json.find('{')?;
    let value: serde_json::Value = serde_json::from_str(&json[start..]).ok()?;
    let address: IpAddr = value.get("ip_address")?.as_str()?.trim().parse().ok()?;
    neko_domain::is_publishable_endpoint(address).then_some(address)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The one line this whole module exists for: the field Colima actually prints.
    #[test]
    fn colimas_own_answer_names_the_address() {
        // Captured verbatim from `colima status --json` on macOS 26 with Colima 0.9 (ADR-0071).
        let observed = r#"{"display_name":"colima","driver":"macOS Virtualization.Framework","arch":"aarch64","runtime":"docker","mount_type":"virtiofs","ip_address":"192.168.64.2","docker_socket":"unix://~/.colima/default/docker.sock","containerd_socket":"unix://~/.colima/default/containerd.sock","kubernetes":false,"cpu":4,"memory":4294967296,"disk":107374182400}"#;
        assert_eq!(
            parse_colima_status(observed),
            Some("192.168.64.2".parse().expect("an address"))
        );
    }

    /// `colima list --json` is newline-delimited and names `address`, not `ip_address`. A stopped
    /// profile has no address; a running one must survive the fallback, because loopback cannot
    /// publish the resolver on macOS.
    #[test]
    fn the_list_fallback_finds_a_running_profile_and_skips_a_stopped_one() {
        let observed = concat!(
            r#"{"name":"other","status":"Stopped","arch":"aarch64","cpus":2,"memory":2147483648,"disk":107374182400,"address":"192.168.64.9","runtime":"docker"}"#,
            "\n",
            r#"{"name":"default","status":"Running","arch":"aarch64","cpus":4,"memory":4294967296,"disk":107374182400,"address":"192.168.64.2","runtime":"docker"}"#,
            "\n"
        );
        assert_eq!(
            parse_colima_list(observed),
            Some("192.168.64.2".parse().expect("an address"))
        );
        assert_eq!(
            parse_colima_list(r#"{"status":"Stopped","address":"192.168.64.2"}"#),
            None,
            "a stopped VM has no address to publish on"
        );
        assert_eq!(
            parse_colima_list(r#"{"status":"Running","address":"0.0.0.0"}"#),
            None,
            "a wildcard is never a reachable VM address"
        );
    }

    /// A runtime that is not Colima, and a Colima that cannot be read, both answer `None`.
    ///
    /// `None` is what makes the caller fall back to loopback, which is a *supported* answer — so the
    /// failures here must not be distinguishable from "there is nothing to ask".
    #[test]
    fn an_unreadable_or_foreign_answer_is_none() {
        for not_an_answer in [
            "",
            "colima is not running",
            "{}",
            r#"{"ip_address":null}"#,
            r#"{"ip_address":"not-an-address"}"#,
            r#"{"ip_address":"::"}"#,
            r#"{"ip_address":"0.0.0.0"}"#,
        ] {
            assert_eq!(
                parse_colima_status(not_an_answer),
                None,
                "{not_an_answer:?} must not become an address"
            );
        }
    }

    /// A log line before the object does not make the object unreadable.
    #[test]
    fn the_object_is_found_after_leading_output() {
        let noisy = "level=info msg=\"colima is running\"\n{\"ip_address\":\"10.0.0.5\"}\n";
        assert_eq!(
            parse_colima_status(noisy),
            Some("10.0.0.5".parse().expect("an address"))
        );
    }

    /// The fallback is loopback, and it is a real answer rather than an absence.
    ///
    /// This test runs on every platform and asserts the property that matters on each: where the
    /// runtime is local, the address is loopback; where it is a VM this build cannot ask, it is still
    /// loopback — and the readiness wait, not this function, is what reports that a mapping never
    /// appeared.
    #[tokio::test]
    async fn the_fallback_is_loopback_and_is_never_a_wildcard() {
        let address = publish_address().await;
        assert!(
            neko_domain::is_publishable_endpoint(address),
            "{address} is not an address a resolver may be published on"
        );
        if cfg!(not(target_os = "macos")) {
            assert_eq!(
                address, DNS_LOOPBACK,
                "a local container runtime binds the published port itself"
            );
        }
    }

    /// Forgetting the answer makes the next call ask again, and asking twice is stable.
    #[tokio::test]
    async fn the_answer_is_remembered_and_can_be_forgotten() {
        let first = publish_address().await;
        assert_eq!(
            publish_address().await,
            first,
            "the second call must not disagree with the first"
        );
        forget();
        assert_eq!(
            publish_address().await,
            first,
            "forgetting re-asks the runtime, which answers the same thing"
        );
    }
}
