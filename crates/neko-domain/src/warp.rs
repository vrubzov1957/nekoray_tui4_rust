//! The WARP subsystem's own vocabulary (the zapret2 + WARP handbook §6.2, §7.2, `ADR-0078`).
//!
//! # What this module is, and what it deliberately is not
//!
//! Cloudflare WARP is an **emergency channel**: a tunnel that exists so that a machine which cannot
//! reach anything useful otherwise still can. It is therefore deliberately *not* modelled as a server.
//! There is no `ServerSpec::Warp`, no `RequiredBackend::Warp`, no runtime slot and no group kind for it
//! (rule §22.13). What there is, when the channel works, is one ordinary SOCKS row on loopback, and
//! everything in the product that already works with an ordinary SOCKS row — the Primary role, the AUX
//! hotkeys, TUN, the system proxy, traffic accounting — works with WARP without a line of new code.
//!
//! So this module carries only the facts the interface and the operation layer need, and the discipline
//! it enforces is the same one the DNS snapshot enforces (`ADR-0073`/`ADR-0077`, handbook §7.2): **the
//! interface may not claim a state the subsystem is not in**. [`WarpPhase::Up`] in particular means the
//! process is alive *and* the last probe answered `warp=on|plus`. A listening socket is not `Up`.
//!
//! # What lives elsewhere, and why
//!
//! * **Secrets** (`device id`, `access token`, `private key`) are `neko_runtime::warp::account`, not
//!   here. They are written to one `0600` file and never enter `SQLite`, a backup, an export, an event or
//!   an API response — rules §22.11 and §22.12. Nothing in this module can hold a secret, which is the
//!   point: [`WarpSnapshot`] is what the API returns, so it is a type that *cannot* leak one.
//! * **Transport variants** are `neko_runtime::warp::variants` in W-2. A variant is a compile-time
//!   table, not configuration, and this module only carries the variant's identifier as a string.
//! * **`Absent` is a fact about a file.** It is derived from whether `account.json` exists and parses,
//!   never from a database column (handbook §8.3): a backup restored onto another machine carries a
//!   `registered_at` and still has no account, and calling that machine registered would be a lie.

use crate::{ErrorCode, ServerId};
use serde::{Deserialize, Serialize};

/// The name of the group WARP's SOCKS row lives in.
///
/// A name rather than a kind, because WARP does not get a kind: it is an ordinary group holding an
/// ordinary row, which is what makes §22.13 hold by construction rather than by discipline.
pub const WARP_GROUP_NAME: &str = "WARP";

/// The display name of the one row that may point at the sidecar.
///
/// Spelled out rather than derived from the port so that the row's name survives a move of the base
/// port — a user who reads `WARP 127.0.0.1:2096` in one run and `WARP 127.0.0.1:3171` in the next has
/// no way to tell it is the same row.
pub const WARP_ROW_NAME: &str = "WARP (локальный sidecar)";

/// Where the WARP subsystem is, as far as anything observed can say.
///
/// The ordering is the state machine's shape, not a rank: [`WarpPhase::Absent`] and [`WarpPhase::Idle`]
/// are the two ends of "no tunnel", and everything between them is a transition or a failure.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarpPhase {
    /// No usable `account.json`. **Derived from the file**, not from a stored flag (handbook §8.3).
    #[default]
    Absent,
    /// Registered, and the sidecar is not running. Nothing is claimed about reachability.
    Idle,
    /// A variant is being started, or the port is being waited for. The button shows activity.
    Starting,
    /// The process is alive **and** the last probe answered `warp=on|plus`. Both, never either.
    Up,
    /// The sidecar died, or every variant failed. The incident is filled in; nothing was switched over
    /// behind the user's back.
    Failed,
}

impl WarpPhase {
    /// The stable string this phase is stored, logged and rendered as.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Absent => "absent",
            Self::Idle => "idle",
            Self::Starting => "starting",
            Self::Up => "up",
            Self::Failed => "failed",
        }
    }

    /// Whether the tunnel is carrying traffic as far as the last observation can tell.
    ///
    /// `Failed` is excluded on purpose: a channel that broke is not a channel that is merely not
    /// engaged, and collapsing the two into one predicate is how a failure ends up rendered as "off".
    #[must_use]
    pub const fn is_engaged(self) -> bool {
        matches!(self, Self::Up)
    }
}

/// What one probe of one variant concluded.
///
/// `Off` is a successful answer and a negative one: the request completed and Cloudflare said the
/// connection is *not* through WARP. That is a different fact from [`WarpVerdict::Unreachable`], and
/// keeping them apart is what lets `warp test` tell "this endpoint is reachable and is not ours" from
/// "this endpoint did not answer" — the first is a variant problem, the second a network problem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarpVerdict {
    /// The trace body said `warp=on`.
    On,
    /// The trace body said `warp=plus` — WARP+, which is the same tunnel on a paid plan.
    Plus,
    /// The request succeeded and Cloudflare reported a connection that is not through WARP.
    Off,
    /// No answer at all within the budget: DNS, TCP, TLS or the tunnel.
    Unreachable,
    /// Something answered, but not with a trace this parser understands.
    Error,
}

impl WarpVerdict {
    /// Whether this verdict means the emergency channel works on the variant that produced it.
    ///
    /// The one predicate `Up` is defined by. `Off` deliberately does not count: a reachable Cloudflare
    /// edge that reports the client is *not* tunnelled is exactly the state that would make a
    /// "connected" indicator lie while nothing routes anywhere.
    #[must_use]
    pub const fn is_tunnelled(self) -> bool {
        matches!(self, Self::On | Self::Plus)
    }

    /// The stable string this verdict is stored and rendered as.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Plus => "plus",
            Self::Off => "off",
            Self::Unreachable => "unreachable",
            Self::Error => "error",
        }
    }
}

/// One variant's probe, as the interface and the incident record see it.
///
/// The `detail` is **already redacted** at the point it is constructed (handbook §15.2, `ADR-0078`
/// decision 6). This type is serialized into events and API responses, so a field that bypassed
/// redaction upstream would be a leak with three downstream copies — there is nothing here to filter
/// at the boundary, by design.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpProbeReport {
    /// The `WarpVariant::id` this probe was for.
    pub variant: String,
    /// When the probe ran, in Unix milliseconds.
    pub at_ms: i64,
    pub verdict: WarpVerdict,
    /// The round trip Cloudflare reported in the trace body, when the body carried one.
    pub latency_ms: Option<u32>,
    /// Redacted: never an account address, a token or a key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl WarpProbeReport {
    /// Whether this probe found a working tunnel.
    #[must_use]
    pub fn is_success(&self) -> bool {
        self.verdict.is_tunnelled()
    }
}

/// One failure of the subsystem, with the evidence that narrows it.
///
/// Kept apart from [`PublicError::detail`](crate::PublicError::detail) — which is one sentence — because
/// the user's next action depends on *which* variants failed and how. "WARP is unreachable" and
/// "three of four variants are unreachable and the fourth answered `warp=off`" are the same phase and
/// different problems.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpIncident {
    pub code: ErrorCode,
    /// A sentence in the user's language, naming what to do next.
    pub message: String,
    /// Every variant that was tried, in the order it was tried.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub per_variant: Vec<WarpProbeReport>,
}

/// The whole of what the interface may say about WARP.
///
/// A `WarpSnapshot` is what `GET /v1/warp` returns, what a `w` press acts on, and what the header
/// renders. It contains **no secrets by construction** (handbook §13.5): there is no field here that
/// could hold one, so "the API never returns a secret" is a property of the type rather than a promise
/// about a filter someone will forget to apply.
///
/// The four boolean fields are four **independent observations**, not flags of one: the process can be
/// running while the account is gone from the disk (a half-cleaned install), and the account can exist
/// while the engine cannot be found (a partial upgrade). Folding them into an enum would have to invent
/// a state for each combination and would make one of them unreachable, which is worse than a struct
/// that says what it saw.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpSnapshot {
    /// Increments on every transition, so a client can tell a fresh snapshot from a stale one.
    pub generation: u64,
    pub phase: WarpPhase,
    /// Whether `account.json` exists and parses. This — not `phase` alone — is the registration fact.
    pub registered: bool,
    pub tos_accepted: bool,
    /// Whether `usque` was found and reported a version. False is an ordinary state with an ordinary
    /// remedy, never a panic and never a silent degradation.
    pub engine_available: bool,
    /// The sidecar's port, always [`crate::ports::warp_port`] of the configured base.
    pub port: u16,
    /// The variant being started or running, while the phase is `Starting` or `Up`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    /// The SOCKS row in the `WARP` group, once it exists. The user can delete that row; the field then
    /// goes back to `None` and the next `up` recreates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_id: Option<ServerId>,
    /// Whether the Primary role is currently held by the WARP row.
    pub primary_held: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_probe: Option<WarpProbeReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incident: Option<WarpIncident>,
}

impl Default for WarpSnapshot {
    /// The state a machine with no WARP files is in: absent, unregistered, no engine claim, no row.
    fn default() -> Self {
        Self {
            generation: 0,
            phase: WarpPhase::Absent,
            registered: false,
            tos_accepted: false,
            engine_available: false,
            port: crate::ports::warp_port(crate::ports::DEFAULT_BASE_PORT),
            variant: None,
            server_id: None,
            primary_held: false,
            last_probe: None,
            incident: None,
        }
    }
}

impl WarpSnapshot {
    /// Whether the account file is the reason the phase is `Absent`.
    ///
    /// A snapshot that says `Absent` while `registered` is true is the restored-backup case, and it is
    /// a legitimate combination rather than a contradiction to be smoothed over: the database remembers
    /// a registration, the machine has no account file, and the user has to run setup again
    /// (handbook §8.3).
    #[must_use]
    pub fn is_absent_without_account(&self) -> bool {
        self.phase == WarpPhase::Absent && !self.registered
    }

    /// A one-line verdict for `doctor`, in the order handbook §15.3 prescribes: the **first** reason
    /// that applies, not a list of all of them.
    ///
    /// The order is chosen so the answer is the one thing to fix next. A missing account is fixed by
    /// running a command; a missing binary by installing a file; a missing successful probe by moving
    /// the network. Reporting "no account, no binary, no probe" for a fresh installation would name
    /// three problems where there is one, and the last two are consequences of the first.
    #[must_use]
    pub fn emergency_channel_summary(&self) -> String {
        if self.phase.is_engaged() {
            let variant = self.variant.as_deref().unwrap_or("?");
            return format!("аварийный канал доступен (вариант {variant})");
        }
        if !self.registered {
            return "аварийный канал недоступен: нет аккаунта (warp setup)".to_owned();
        }
        if !self.tos_accepted {
            return "аварийный канал недоступен: не приняты условия Cloudflare".to_owned();
        }
        if !self.engine_available {
            return "аварийный канал недоступен: нет бинарника usque".to_owned();
        }
        let probed = self
            .last_probe
            .as_ref()
            .is_some_and(WarpProbeReport::is_success);
        if !probed {
            return "аварийный канал недоступен: нет ни одной успешной пробы".to_owned();
        }
        // `Up` would have been true if the last probe succeeded and the process were alive, so
        // reaching here with a successful probe means the sidecar is not running. Saying "not started"
        // rather than "no successful probe" is the whole reason the summary checks the probe *after*
        // the phase.
        "аварийный канал доступен, но не запущен".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listening_socket_is_not_up() {
        // The property handbook §7.2 and rule §22.18 exist for: `Up` is a conjunction, so a phase that
        // could be set from "the port is bound" would let the header claim a tunnel that carries
        // nothing.
        assert!(WarpPhase::Up.is_engaged());
        for phase in [
            WarpPhase::Absent,
            WarpPhase::Idle,
            WarpPhase::Starting,
            WarpPhase::Failed,
        ] {
            assert!(
                !phase.is_engaged(),
                "{phase:?} must not read as a live tunnel"
            );
        }
    }

    #[test]
    fn only_on_and_plus_count_as_tunnelled() {
        assert!(WarpVerdict::On.is_tunnelled());
        assert!(WarpVerdict::Plus.is_tunnelled());
        // `Off` is a *successful* answer with a negative result, and treating it as a failure loses the
        // distinction that tells a broken endpoint from a blocked network.
        assert!(!WarpVerdict::Off.is_tunnelled());
        assert!(!WarpVerdict::Unreachable.is_tunnelled());
        assert!(!WarpVerdict::Error.is_tunnelled());
    }

    #[test]
    fn the_summary_names_the_first_reason_and_not_the_consequences() {
        let mut snapshot = WarpSnapshot::default();
        assert_eq!(
            snapshot.emergency_channel_summary(),
            "аварийный канал недоступен: нет аккаунта (warp setup)",
            "a fresh installation has three missing things and one of them is the cause"
        );

        snapshot.registered = true;
        assert_eq!(
            snapshot.emergency_channel_summary(),
            "аварийный канал недоступен: не приняты условия Cloudflare"
        );

        snapshot.tos_accepted = true;
        assert_eq!(
            snapshot.emergency_channel_summary(),
            "аварийный канал недоступен: нет бинарника usque"
        );

        snapshot.engine_available = true;
        assert_eq!(
            snapshot.emergency_channel_summary(),
            "аварийный канал недоступен: нет ни одной успешной пробы"
        );

        // A successful probe with a dead sidecar is a different sentence, not the same one.
        snapshot.last_probe = Some(WarpProbeReport {
            variant: "h3".to_owned(),
            at_ms: 0,
            verdict: WarpVerdict::On,
            latency_ms: Some(42),
            detail: None,
        });
        assert_eq!(
            snapshot.emergency_channel_summary(),
            "аварийный канал доступен, но не запущен"
        );

        snapshot.phase = WarpPhase::Up;
        snapshot.variant = Some("h3".to_owned());
        assert_eq!(
            snapshot.emergency_channel_summary(),
            "аварийный канал доступен (вариант h3)"
        );
    }

    #[test]
    fn a_snapshot_default_is_the_state_of_a_machine_with_no_warp_files() {
        let snapshot = WarpSnapshot::default();
        assert_eq!(snapshot.phase, WarpPhase::Absent);
        assert!(!snapshot.registered);
        assert!(!snapshot.tos_accepted);
        assert!(!snapshot.engine_available);
        assert!(!snapshot.primary_held);
        assert_eq!(
            snapshot.port,
            crate::ports::warp_port(crate::ports::DEFAULT_BASE_PORT)
        );
        assert!(snapshot.is_absent_without_account());
    }

    #[test]
    fn a_restored_backup_is_absent_and_registered_at_the_same_time() {
        // Handbook §8.3: the phase comes from the file, the column survives the move. The combination
        // is real, and the type must be able to say it without a comment having to explain a
        // contradiction.
        let snapshot = WarpSnapshot {
            registered: true,
            ..WarpSnapshot::default()
        };
        assert_eq!(snapshot.phase, WarpPhase::Absent);
        assert!(!snapshot.is_absent_without_account());
        assert_eq!(
            snapshot.emergency_channel_summary(),
            "аварийный канал недоступен: не приняты условия Cloudflare",
            "setup has to run again on this machine; the stored row is not evidence of an account"
        );
    }

    #[test]
    fn phases_verdicts_and_reports_round_trip_through_serde() {
        for phase in [
            WarpPhase::Absent,
            WarpPhase::Idle,
            WarpPhase::Starting,
            WarpPhase::Up,
            WarpPhase::Failed,
        ] {
            let json = serde_json::to_string(&phase).expect("serialize");
            assert_eq!(json, format!("\"{}\"", phase.as_str()));
            assert_eq!(
                serde_json::from_str::<WarpPhase>(&json).expect("round"),
                phase
            );
        }
        for verdict in [
            WarpVerdict::On,
            WarpVerdict::Plus,
            WarpVerdict::Off,
            WarpVerdict::Unreachable,
            WarpVerdict::Error,
        ] {
            let json = serde_json::to_string(&verdict).expect("serialize");
            assert_eq!(json, format!("\"{}\"", verdict.as_str()));
            assert_eq!(
                serde_json::from_str::<WarpVerdict>(&json).expect("round"),
                verdict
            );
        }
        let snapshot = WarpSnapshot {
            phase: WarpPhase::Up,
            registered: true,
            tos_accepted: true,
            engine_available: true,
            variant: Some("h2".to_owned()),
            primary_held: true,
            last_probe: Some(WarpProbeReport {
                variant: "h2".to_owned(),
                at_ms: 1_700_000_000_000,
                verdict: WarpVerdict::Plus,
                latency_ms: Some(88),
                detail: Some("warp=plus".to_owned()),
            }),
            ..WarpSnapshot::default()
        };
        let json = serde_json::to_string(&snapshot).expect("serialize");
        assert_eq!(
            serde_json::from_str::<WarpSnapshot>(&json).expect("round"),
            snapshot
        );
    }

    #[test]
    fn the_serialised_snapshot_has_exactly_the_fields_it_is_allowed_to_have() {
        // Handbook §13.5: `GET /v1/warp` returns a `WarpSnapshot`, and it must not return a secret.
        // Asserting that by type is the strong form of the promise — a field that *could* hold a token
        // would show up here as a key that is not on this list. The list is therefore written out
        // rather than derived from the struct, which would make the test a tautology.
        let value = serde_json::to_value(WarpSnapshot {
            generation: 3,
            phase: WarpPhase::Up,
            registered: true,
            tos_accepted: true,
            engine_available: true,
            port: 2096,
            variant: Some("h3".to_owned()),
            server_id: Some(ServerId::default()),
            primary_held: true,
            last_probe: Some(WarpProbeReport {
                variant: "h3".to_owned(),
                at_ms: 1,
                verdict: WarpVerdict::On,
                latency_ms: Some(1),
                detail: None,
            }),
            incident: None,
        })
        .expect("serialize");
        let mut keys: Vec<&str> = value
            .as_object()
            .expect("an object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "engine_available",
                "generation",
                "last_probe",
                "phase",
                "port",
                "primary_held",
                "registered",
                "server_id",
                "tos_accepted",
                "variant",
            ]
        );
        for forbidden in [
            "access_token",
            "private_key",
            "token",
            "license",
            "password",
            "id",
            "endpoint_v4",
            "ipv4",
        ] {
            assert!(
                value.get(forbidden).is_none(),
                "the snapshot must not carry `{forbidden}`"
            );
        }
    }
}
