use crate::OperationId;
use serde::{Deserialize, Serialize};
use std::fmt;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidArgument,
    NotFound,
    StaleRevision,
    Conflict,
    RuntimeConflict,
    RuntimeBusy,
    RuntimeOwnedElsewhere,
    RuntimeForeign,
    ConnectionLimit,
    PortBusy,
    AuthRequired,
    PermissionDenied,
    UnsupportedEnvironment,
    UnsupportedProtocol,
    SingBoxIncompatible,
    SingBoxCheckFailed,
    /// A sidecar engine binary is not installed, or is installed but unusable (`ADR-0209`).
    ///
    /// Its own code rather than [`Self::NotFound`]: the remedy is a binary the release bundle
    /// carries, and the refusal names it. Deliberately **not** `WarpEngineUnavailable` — an
    /// `AmneziaWG` node, or an Xray-required AUX in a chain, is not the WARP subsystem, and the notice
    /// a user needs says which binary and where to get it.
    SidecarEngineUnavailable,
    /// A sidecar process started but the tunnel did not carry traffic (`ADR-0209`).
    ///
    /// The generic sibling of [`Self::WarpUnreachable`]: "it ran and nothing came out" is the same
    /// state for an `AmneziaWG` tunnel as for WARP, and the WARP code's name would be a claim about a
    /// subsystem this node is not in.
    SidecarUnreachable,
    ExternalProcessFailed,
    SubscriptionFetchFailed,
    ParseFailed,
    ImportExpired,
    TestBusy,
    Timeout,
    Cancelled,
    DatabaseBusy,
    DatabaseError,
    IoError,
    ApiIncompatible,
    Internal,
    ClipboardBackendUnavailable,
    TunAuthorizationRequired,
    /// A required technique is unavailable on the current platform/tier, so `Enable` was refused.
    ZapretCapabilityUnsupported,
    /// No zapret engine is installed or buildable for this platform/architecture.
    ZapretEngineUnavailable,
    /// An asset referenced by SHA-256 is not materialised locally and is not in the catalog pack.
    ZapretAssetMissing,
    /// A raw-tier engine was requested while a TUN profile owns the runtime on Windows/Linux.
    ZapretMutualExclusionTun,
    /// The target zapret engine cannot express a technique or knob the IR carries, so the compiler
    /// refused rather than emitting an artifact that silently means something else (handbook §11.2,
    /// which names this failure mode `IncompatibleField`).
    ZapretIncompatibleField,
    /// A `nfqws2` strategy names a Lua function that is not in the pinned zapret2 index (handbook
    /// §6.3 X3, §9.2 rule 4). Without the index the engine would start and silently do nothing.
    ZapretLuaUnknownFunction,
    /// An AUX connection or a measurement was asked for while chain mode needs an applied chain and
    /// there is none (`CD-12`, chain handbook §8.2).
    ///
    /// This is the **fail-closed** refusal, and it is the reason it is an error rather than a
    /// warning: the alternative to refusing is running the node directly, which is the one outcome
    /// the user switched chain mode on to prevent. The message says "connect the primary first"
    /// rather than naming any of the machinery (`R15`).
    ChainRequiresPrimary,
    /// A node cannot be put behind a chain, and the user asked for exactly that (chain handbook
    /// §4.5, §8.1 `ConnectAux`, M-7).
    ///
    /// Distinct from [`Self::UnsupportedProtocol`], which is the same *word* about a different
    /// situation: a node the product cannot run at all keeps the ordinary refusal, while this one
    /// names a node that runs fine and only cannot be chained. The two carry different advice — M-7
    /// says "use another node, or a `WireGuard` node for WARP", the ordinary refusal says the node
    /// cannot be used — so collapsing them would put the wrong sentence in front of one of the two.
    /// The **block reason** travels in the error's `detail`, from the one sentence
    /// `neko_control::chain::refusal_text` builds, so every site that refuses says the same thing.
    ChainUnsupportedProtocol,
    /// A server was asked to become an AUX channel while it already holds the **Primary** role (chain
    /// handbook §7.5 M-9).
    ///
    /// The plan model gives a server one role: the compiled plan is keyed by `ServerId` in four
    /// places (`load_runtime_specs`, `CompileInput`, the compiler's lookups, the coordinator's) and
    /// the WARP sidecar is keyed by the node id, so one server cannot be compiled twice with two
    /// different configs. `toggle_aux` used to express that by treating *any* existing entry as a
    /// removal, which made `+` on the Primary row **tear the Primary down** — a defect, and the
    /// reason this code exists: the refusal names the rule instead of performing a different action
    /// than the key asked for.
    ///
    /// The message says what the model is and what to do about it; the reason a chain of one is
    /// pointless travels in the `detail`. M-9 presents it as a single-button notice, the shape M-5
    /// and M-7 already use, because the daemon is refusing rather than asking.
    AuxMatchesPrimary,
    /// A server was asked to become an AUX channel while it already holds a **third-level** role.
    ///
    /// The AUX key owns the second level; a third-level chain is removed by the mega key that created
    /// it (`shift+m` on its AUX, then `shift+<n>` on the row). Treating the key as a removal would let
    /// an ordinary `+` dismantle a working chain behind the user's back — the same class of defect
    /// [`Self::AuxMatchesPrimary`] exists to name, one level down.
    ServerHoldsMegaRole,
    /// A server was asked to become a **third-level** member while it already holds an AUX channel.
    ///
    /// The mirror of [`Self::ServerHoldsMegaRole`], one level down: one server is compiled into one
    /// process, and the AUX channel's listener lives in a different process from the child's. The mega
    /// key refuses instead of silently converting the channel — which would move traffic that a user
    /// is already sending through that port.
    MegaMatchesAux,
    /// The saved snapshot cannot be restored (snapshot handbook §10.4).
    ///
    /// The plan refused — the schema is unknown, the layer is corrupt, its profile is gone or
    /// belongs to another one, or the chain's Primary is missing. The **reason** travels in the
    /// error's `detail`, from the one sentence `neko-tui::layer_view` builds, so the HTTP response
    /// and the modal say the same thing. This is the only one of the four layer codes that is ever
    /// an HTTP status (`422`); the other three are operation outcomes.
    LayerRefused,
    /// The restore could not bring the chain's **primary** up, so it applied nothing
    /// (`ADR-0249`).
    ///
    /// Distinct from [`Self::SidecarUnreachable`], which is about one engine: this one is the
    /// fail-closed verdict for the whole transaction. A chain is a topology, and applying its AUX
    /// members without the carrier would start every one of them **outside** the chain — the exact
    /// outcome chain mode exists to prevent. The snapshot is kept, and a daemon start retries with
    /// backoff while the network is unavailable.
    ChainCarrierUnavailable,
    /// The restore ran but some elements were skipped (snapshot handbook §9.2 T11).
    ///
    /// Delivered as a `Finished` operation **with** an error, which is the shape the footer's
    /// severity rule exists for: `error.is_some()` is what makes it red, not the state (§13.7).
    LayerPartial,
    /// The restore failed and the previous state was put back (snapshot handbook §9.4 RB-6).
    LayerRolledBack,
    /// The restore and its rollback both failed; the runtime needs a manual reset (snapshot
    /// handbook §9.4 RB-7). The message names the `\` reset key.
    LayerRecoveryNeeded,
    /// There is no WARP account file, so there is nothing to bring the emergency channel up with
    /// (handbook §6.3 X3). The remedy is `nekotui warp setup`, which needs a working connection or an
    /// explicit `--via` proxy.
    WarpNotRegistered,
    /// Cloudflare's terms have not been accepted, and accepting them is an explicit act. Checked
    /// *before* the registration request is made, so a refused setup never creates a device.
    WarpTosRequired,
    /// The WARP engine (`xray`) is not where the resolver looked, or it could not be started.
    /// Reported with the places that were searched, so the fix is a path rather than a guess.
    WarpEngineUnavailable,
    /// No transport variant produced `warp=on|plus`. The detail carries the per-variant probe table,
    /// because "it did not work" and "it worked on the third variant" are different facts.
    WarpUnreachable,
    /// A WARP profile was named that the catalogue does not hold (supplement v2 `ADR-0100`). Its own
    /// code rather than `NotFound`, because the remedy is a list — the user has to see which profiles
    /// exist — and because a stale id from a TUI that has not refreshed must read as "that one is
    /// gone" rather than "this machine has no WARP".
    WarpProfileNotFound,
    /// A file the user offered as a WARP profile is a valid `WireGuard` configuration for something
    /// else, or is malformed in a way the import cannot repair (supplement v2 `ADR-0100`).
    ///
    /// Distinct from [`ErrorCode::ParseFailed`], which means "this is not a configuration file at
    /// all". The two have different next steps: one is "you picked the wrong file", the other is
    /// "this file is for a server this product cannot run" — and the message says which.
    WarpProfileImportRejected,
    /// The requested device × endpoint pair already exists as a WARP node (`ADR-0217`).
    ///
    /// The remedy is another endpoint or another device — the panel says which pair collided — so it
    /// is not `Conflict` (a revision race) and not `InvalidArgument` (a malformed request).
    WarpEndpointDuplicate,
    /// Proton's guest flow asked for human verification (`Code 9001`/`12087`).
    ///
    /// Its own code because the remedy is a person, not a retry: the acquire stops and names the URL,
    /// and nothing in the product loops against a CAPTCHA.
    ProtonHumanVerification,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicError {
    pub code: ErrorCode,
    pub message: String,
    pub detail: Option<String>,
    pub retryable: bool,
    pub operation_id: Option<OperationId>,
    pub current_revision: Option<u64>,
}

impl fmt::Debug for PublicError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PublicError")
            .field("code", &self.code)
            .field("message", &self.message)
            .field("detail", &self.detail)
            .field("retryable", &self.retryable)
            .field("operation_id", &self.operation_id)
            .field("current_revision", &self.current_revision)
            .finish()
    }
}

impl fmt::Display for PublicError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for PublicError {}

impl PublicError {
    #[must_use]
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            detail: None,
            retryable: false,
            operation_id: None,
            current_revision: None,
        }
    }

    #[must_use]
    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    #[must_use]
    pub const fn retryable(mut self, retryable: bool) -> Self {
        self.retryable = retryable;
        self
    }

    #[must_use]
    pub const fn with_revision(mut self, revision: u64) -> Self {
        self.current_revision = Some(revision);
        self
    }
}

#[derive(Debug, Error)]
pub enum AppError {
    #[error("{0}")]
    Public(#[from] PublicError),
    #[error("internal error: {0}")]
    Internal(String),
}

pub type AppResult<T> = Result<T, PublicError>;
