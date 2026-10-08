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

/// The name of the group WARP's SOCKS rows live in.
///
/// A name rather than a kind, because WARP does not get a kind: it is an ordinary group holding
/// ordinary rows, which is what makes §22.13 hold by construction rather than by discipline.
pub const WARP_GROUP_NAME: &str = "WARP";

// There was a second constant here, `WARP_ROW_NAME` — the display name of the one row that could
// point at the sidecar — and `ADR-0112` removed it with the ceiling it described. A row is now named
// after the **profile** it publishes (`ensure_row_for`), so the name is per-node and the constant has
// nothing to spell: a fixed name would be a fixed number of rows again, which is the thing the pivot
// removed.

/// The name the legacy single `account.json` is given when it is materialised into the catalogue.
///
/// Named rather than generated so that the first-run migration is idempotent **by name**: a machine
/// that already has this profile must not grow a second copy of the same account on the next launch.
/// It says `MASQUE` because that is the transport the legacy registration actually produced — the
/// account file predates the WireGuard branch (`ADR-0078` decision 2, supplement C6).
pub const WARP_LEGACY_PROFILE_NAME: &str = "WARP (MASQUE)";

/// The id the legacy `account.json` is given when it is materialised into the catalogue.
///
/// A fixed string rather than a ULID for the same reason the name is fixed: the legacy profile is
/// *the* row that migration creates, and a second id per launch would be a second copy of the same
/// account. It is not ULID-shaped, which is deliberate — a reader can tell at a glance which profile
/// came from the migration and which one this product registered.
pub const WARP_LEGACY_PROFILE_ID: &str = "legacy-masque";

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

/// Which program carries a profile's tunnel.
///
/// An engine is a **property of a profile**, not a global switch (supplement v2 decision C1/D2). The
/// two in the MVP are both already shipped: `xray` (pinned 26.3.27) speaks WireGuard with the
/// release's own `finalmask` noise, and `usque` speaks MASQUE. Neither is fetched at run time.
///
/// `SingboxExt` is the opt-in third engine the supplement defers (its own ADR, its own download, and
/// deliberately **not** an emergency-path component). It is named here so the wire vocabulary does not
/// have to change when it lands, and it is refused everywhere with a message rather than silently
/// treated as one of the two that exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarpEngineKind {
    /// The `xray` sidecar: WireGuard outbound plus `streamSettings.finalmask.udp[noise]`.
    Xray,
    /// The `usque` sidecar: MASQUE over HTTP/3 or HTTP/2.
    Usque,
}

impl WarpEngineKind {
    /// The stable string this engine is stored, logged and rendered as.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Xray => "xray",
            Self::Usque => "usque",
        }
    }

    /// Every engine this build can actually run.
    ///
    /// The list the resolver, the profile modal and `doctor` iterate. It is a slice rather than a
    /// `match` on the enum so a variant added to the type but not to the list shows up as a compile
    /// error in the one place that pairs the two (the exhaustive `match` in
    /// [`Self::requires_transport_flag`]).
    pub const ALL: &'static [Self] = &[Self::Xray, Self::Usque];

    /// Whether this engine's launch needs a per-transport flag (`usque --http2`).
    ///
    /// The exhaustive `match` is the point: adding an engine forces a decision here rather than
    /// silently defaulting to "no flag".
    #[must_use]
    pub const fn requires_transport_flag(self) -> bool {
        match self {
            Self::Xray => false,
            Self::Usque => true,
        }
    }
}

/// The protocol a profile's tunnel speaks.
///
/// Orthogonal to [`WarpEngineKind`] on purpose: the transport is a property of the **registration**
/// (Cloudflare stores one key type per device — supplement C1/D1), while the engine is the program
/// that implements it. A profile that was registered as WireGuard cannot be run by `usque` and a
/// MASQUE profile cannot be run by the Xray-WG renderer; the pair is checked, not assumed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarpTunnelKind {
    /// WireGuard, with the profile's decoy chain rendered as Xray `finalmask` noise.
    ///
    /// Spelled out rather than derived: `rename_all = "snake_case"` renders `WireGuard` as
    /// `wire_guard`, and the wire name is a value stored in `warp_profiles.transport` and compared
    /// against a `CHECK` — it is not a display string to be prettified.
    #[serde(rename = "wireguard")]
    WireGuard,
    /// MASQUE (HTTP/3 or HTTP/2), `usque`'s protocol.
    Masque,
}

impl WarpTunnelKind {
    /// The stable string this transport is stored and rendered as.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WireGuard => "wireguard",
            Self::Masque => "masque",
        }
    }

    /// The engine that can run a profile of this transport, if any is shipped.
    ///
    /// One transport, one engine in the MVP: the mapping is a function rather than a per-profile
    /// choice because a profile whose engine cannot speak its transport is a profile that can never
    /// come up, and the type says so instead of the tunnel failing at connect time.
    #[must_use]
    pub const fn engine(self) -> WarpEngineKind {
        match self {
            Self::WireGuard => WarpEngineKind::Xray,
            Self::Masque => WarpEngineKind::Usque,
        }
    }
}

/// Where a profile came from.
///
/// The two branches of the "add a profile" modal (supplement D5/R2). It matters beyond bookkeeping:
/// only a `Generated` profile has a Cloudflare-side device this product can re-register or delete, and
/// only an `Imported` one can carry a key that somebody else made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarpProfileSource {
    /// Registered by this product against Cloudflare.
    Generated,
    /// Read from a file the user supplied — a `wg-quick`/AmneziaWG `.conf`, or an Xray JSON.
    Imported,
}

impl WarpProfileSource {
    /// The stable string this source is stored and rendered as.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Generated => "generated",
            Self::Imported => "imported",
        }
    }
}

/// One profile as the catalogue, the API and the UI see it.
///
/// **No secret can be in here, by construction.** The private key, the access token and the decoy's
/// bytes live in `<data_dir>/warp/profiles/<id>.json` (mode 0600) and reach neither the database, nor
/// a backup, nor an export, nor this type (rules §22.11/§22.12). What is here is the *shape* of a
/// profile: which engine, which transport, which endpoint it was last pinned to, and what the last
/// probe concluded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpProfileSummary {
    /// The ULID that names the profile and its secrets file. The identity.
    pub id: String,
    /// What the user sees. Not unique — a name is a label, not a key.
    pub name: String,
    pub source: WarpProfileSource,
    pub tunnel: WarpTunnelKind,
    pub engine: WarpEngineKind,
    /// The `IP:port` the profile dials, when one has been chosen. `None` means "the account's own
    /// first endpoint", which is what a freshly registered profile has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// A short label for the decoy chain ("quic", "sip", "custom"), never its bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decoy: Option<String>,
    /// Whether the profile carries a WireGuard `client_id` (`reserved` in Xray's vocabulary).
    pub has_client_id: bool,
    /// Whether the key was made somewhere other than this product — the "its creator knows it" flag.
    pub third_party_key: bool,
    /// When the profile was created, in Unix milliseconds.
    pub created_at_ms: i64,
    /// The last time a probe of this profile reported `on|plus`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_ok_at: Option<i64>,
    /// The variant that last reported `on|plus`. Written only by a probe that saw one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_ok_variant: Option<String>,
    /// The last verdict this profile's probe produced, whatever it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<WarpVerdict>,
    /// The `servers` row this profile publishes as, once one has been created (`ADR-0112`).
    ///
    /// The link the connect path walks in the other direction: a row's id reaches the profile, and
    /// the profile reaches the port its sidecar has to be listening on before that row is dialable.
    /// `None` means the profile has never been ensured, which is an ordinary state for a profile the
    /// user added and never connected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_id: Option<ServerId>,
}

impl WarpProfileSummary {
    /// The one-line rendering the profile table uses: `name · transport · engine · endpoint · decoy`.
    ///
    /// A method rather than a `format!` at the call site so the CLI and the TUI cannot drift into two
    /// descriptions of the same row.
    #[must_use]
    pub fn label(&self) -> String {
        let mut parts = vec![
            self.tunnel.as_str().to_owned(),
            self.engine.as_str().to_owned(),
        ];
        if let Some(endpoint) = &self.endpoint {
            parts.push(endpoint.clone());
        }
        if let Some(decoy) = &self.decoy {
            parts.push(decoy.clone());
        }
        parts.join(" · ")
    }

    /// The verdict cell: `·` never probed, `✓ date`, `✗ …`, `? …` — the shape supplement D8 asks for.
    #[must_use]
    pub fn verdict_cell(&self) -> String {
        match self.verdict {
            None => "·".to_owned(),
            Some(WarpVerdict::On | WarpVerdict::Plus) => "✓".to_owned(),
            Some(WarpVerdict::Off) => "✗ (не через WARP)".to_owned(),
            Some(WarpVerdict::Unreachable) => "✗ нет ответа".to_owned(),
            Some(WarpVerdict::Error) => "? не определён".to_owned(),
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
    /// The catalogue, in display order. Empty on a machine that has never added a profile — which is
    /// a legitimate state, not an error, and is why this is a `Vec` and not an `Option`.
    ///
    /// The legacy single `account.json` is materialised into this list as a profile named
    /// [`WARP_LEGACY_PROFILE_NAME`] the first time the catalogue is read, so the older MASQUE path is
    /// a profile like any other rather than a second model living beside this one (supplement C6).
    #[serde(default)]
    pub profiles: Vec<WarpProfileSummary>,
    /// The profile `up` would start, when the user has chosen one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_profile_id: Option<String>,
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
            profiles: Vec::new(),
            active_profile_id: None,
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
            profiles: Vec::new(),
            active_profile_id: None,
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
                "profiles",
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

    /// The engine and the transport are two axes, and the pair decides what can run (supplement
    /// C1/D1/D2). A profile whose transport cannot be spoken by any shipped engine is unrepresentable
    /// rather than merely unlucky.
    #[test]
    fn the_transport_chooses_the_engine_and_every_engine_is_named_once() {
        assert_eq!(WarpTunnelKind::WireGuard.engine(), WarpEngineKind::Xray);
        assert_eq!(WarpTunnelKind::Masque.engine(), WarpEngineKind::Usque);
        let listed: Vec<WarpEngineKind> = WarpEngineKind::ALL.to_vec();
        assert_eq!(
            listed,
            vec![WarpEngineKind::Xray, WarpEngineKind::Usque],
            "the list the resolver iterates and the enum must not drift"
        );
        // `requires_transport_flag` is an exhaustive match, so a third engine cannot be added
        // without a decision here; the assertion pins the decision the two that exist made.
        assert!(!WarpEngineKind::Xray.requires_transport_flag());
        assert!(WarpEngineKind::Usque.requires_transport_flag());
    }

    #[test]
    fn a_profile_summary_never_has_a_field_a_secret_could_live_in() {
        let profile = WarpProfileSummary {
            id: "01J0PROFILE".to_owned(),
            name: "WARP (WireGuard)".to_owned(),
            source: WarpProfileSource::Generated,
            tunnel: WarpTunnelKind::WireGuard,
            engine: WarpEngineKind::Xray,
            endpoint: Some("162.159.192.8:2408".to_owned()),
            decoy: Some("quic".to_owned()),
            has_client_id: true,
            third_party_key: false,
            created_at_ms: 1_700_000_000_000,
            last_ok_at: None,
            last_ok_variant: None,
            verdict: None,
            server_id: None,
        };
        let value = serde_json::to_value(&profile).expect("serialize");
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
                "created_at_ms",
                "decoy",
                "endpoint",
                "engine",
                "has_client_id",
                "id",
                "name",
                "source",
                "third_party_key",
                "tunnel",
            ],
            "`last_ok_at`/`last_ok_variant`/`verdict` are skipped while empty, and nothing here \
             can hold a key, a token or the decoy's bytes"
        );
        for forbidden in [
            "private_key",
            "access_token",
            "token",
            "license",
            "packet",
            "i1",
        ] {
            assert!(
                value.get(forbidden).is_none(),
                "a profile summary must not carry `{forbidden}`"
            );
        }
        assert_eq!(
            profile.label(),
            "wireguard · xray · 162.159.192.8:2408 · quic"
        );
        assert_eq!(profile.verdict_cell(), "·");
    }

    #[test]
    fn the_verdict_cell_says_which_failure_it_was() {
        let mut profile = WarpProfileSummary {
            id: "p".to_owned(),
            name: "p".to_owned(),
            source: WarpProfileSource::Imported,
            tunnel: WarpTunnelKind::WireGuard,
            engine: WarpEngineKind::Xray,
            endpoint: None,
            decoy: None,
            has_client_id: false,
            third_party_key: true,
            created_at_ms: 0,
            last_ok_at: None,
            last_ok_variant: None,
            verdict: Some(WarpVerdict::Unreachable),
            server_id: None,
        };
        assert_eq!(profile.verdict_cell(), "✗ нет ответа");
        profile.verdict = Some(WarpVerdict::Off);
        assert_eq!(
            profile.verdict_cell(),
            "✗ (не через WARP)",
            "a reachable edge that is not ours is not the same failure as no answer"
        );
        profile.verdict = Some(WarpVerdict::Plus);
        assert_eq!(profile.verdict_cell(), "✓");
        // With no endpoint and no decoy the label is just the two axes.
        assert_eq!(profile.label(), "wireguard · xray");
    }

    #[test]
    fn engines_tunnels_and_sources_round_trip_through_serde() {
        for engine in WarpEngineKind::ALL {
            let json = serde_json::to_string(engine).expect("serialize");
            assert_eq!(json, format!("\"{}\"", engine.as_str()));
            assert_eq!(
                serde_json::from_str::<WarpEngineKind>(&json).expect("round"),
                *engine
            );
        }
        for tunnel in [WarpTunnelKind::WireGuard, WarpTunnelKind::Masque] {
            let json = serde_json::to_string(&tunnel).expect("serialize");
            assert_eq!(json, format!("\"{}\"", tunnel.as_str()));
            assert_eq!(
                serde_json::from_str::<WarpTunnelKind>(&json).expect("round"),
                tunnel
            );
        }
        for source in [WarpProfileSource::Generated, WarpProfileSource::Imported] {
            let json = serde_json::to_string(&source).expect("serialize");
            assert_eq!(json, format!("\"{}\"", source.as_str()));
            assert_eq!(
                serde_json::from_str::<WarpProfileSource>(&json).expect("round"),
                source
            );
        }
    }

    /// The legacy account is materialised under a fixed name, so the first-run migration is
    /// idempotent by name rather than by row count.
    #[test]
    fn the_legacy_profile_has_one_spelled_out_name() {
        assert_eq!(WARP_LEGACY_PROFILE_NAME, "WARP (MASQUE)");
    }
}
