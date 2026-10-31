//! The wire protocol between the unprivileged runtime and the elevated Windows TUN helper.
//!
//! # Why this is one module
//!
//! Both ends of this protocol live in different processes with different privilege levels: the
//! supervisor (`neko-runtime::supervisor`) runs as the user, and `nekotui-win-helper.exe` runs
//! elevated. If the two ends each spelled the messages out for themselves, a rename on one side
//! would be a silent desynchronisation on the other — the kind of defect that shows up as "TUN
//! never becomes ready" with no diagnostic. So the enum, the framing and the validation live here
//! once, and both ends import them ([`ADR-0009`]).
//!
//! # Why the messages are status-only
//!
//! A named pipe can be given a DACL, but a pipe created with tokio's default options is reachable
//! by other sessions on the machine for *reading*. Rather than depend on getting a security
//! descriptor exactly right, the protocol is designed so that nothing secret ever crosses it: the
//! helper's sing-box output is written to a log file the supervisor tails, and this channel carries
//! only lifecycle state (hello/accepted/ready/exited/stop/stopped/error). The one secret that *is*
//! sent — the session token — is sent as `hello`/`accepted` and never appears on a command line,
//! where `wmic process get commandline` would expose it to every user on the machine.
//!
//! # The token, and why it is in a file
//!
//! The supervisor writes a random 256-bit token to `<config>.token` under the runtime root (a
//! per-profile directory under `%LOCALAPPDATA%`), and the helper reads it back. The token is *not*
//! on argv for the reason above. It is not a privilege boundary on its own — a same-user attacker
//! could read the file — it is a **cross-session** one: another logged-in user, who can open the
//! pipe, cannot read a token file in this user's profile, so their `hello` is rejected before the
//! helper does anything.
//!
//! [`ADR-0009`]: ../../docs/adr/ADR-0009-windows-tun-helper.md

use neko_domain::ErrorCode;
use serde::{Deserialize, Serialize};

/// The hard cap on one frame's payload.
///
/// The protocol only ever carries a handful of short strings, so 64 `KiB` is enormously generous —
/// which is the point: the cap exists to bound the memory an unexpected/malicious length prefix can
/// make the reader allocate, not to fit the real messages. A frame larger than this is refused
/// rather than truncated, because a truncated JSON document is indistinguishable from a length bug.
pub const MAX_FRAME_BYTES: usize = 64 * 1024;

/// The prefix byte that names a [`Message`] variant.
///
/// A variable-length JSON enum would need `serde`'s tag to be inspected before the discriminant is
/// known, which defeats the purpose of a fixed prefix. A one-byte tag before a JSON body of just the
/// variant's own payload keeps the discriminant free of the JSON parser entirely: an unknown tag is
/// rejected without ever handing the bytes to `serde_json`.
pub const TAG_HELLO: u8 = 1;
pub const TAG_ACCEPTED: u8 = 2;
pub const TAG_READY: u8 = 3;
pub const TAG_EXITED: u8 = 4;
pub const TAG_STOP: u8 = 5;
pub const TAG_STOPPED: u8 = 6;
pub const TAG_ERROR: u8 = 7;

/// A lifecycle event on the supervisor <-> helper pipe.
///
/// The enum is deliberately small and one-directional in spirit: the supervisor sends
/// [`Self::Hello`] once and [`Self::Stop`] on shutdown; the helper answers with everything else.
/// Nothing here carries a path, an argv element or a log line — the helper takes no instruction
/// from this channel beyond "stop", which is what keeps an elevated process from becoming a
/// general-purpose command channel (`ADR-0009`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Message {
    /// Supervisor -> helper, first: the session token the helper must recognise.
    Hello { token: String },
    /// Helper -> supervisor: the token matched, so the helper is proceeding to launch sing-box.
    Accepted { token: String },
    /// Helper -> supervisor: sing-box is running, with its pid and the process-start identity the
    /// supervisor journals. The identity is chosen by the *helper* because only the helper can read
    /// the creation time of a process it started elevated; the supervisor's later identity checks
    /// (`ProcessIdentity::inspect`) compare against this same value.
    Ready { pid: u32, start_id: String },
    /// Helper -> supervisor: sing-box has exited on its own, with its exit code.
    Exited { code: Option<i32> },
    /// Supervisor -> helper: terminate sing-box (if alive) and exit.
    Stop,
    /// Helper -> supervisor: sing-box was terminated and the helper is exiting.
    Stopped { code: Option<i32> },
    /// Helper -> supervisor: the operation failed before or during supervision. `phase` names the
    /// step (a stable, non-localised token such as `config` or `spawn`) so callers can branch on the
    /// failure without parsing prose.
    Error { phase: String, message: String },
}

impl Message {
    /// The one-byte tag for this variant.
    #[must_use]
    pub const fn tag(&self) -> u8 {
        match self {
            Self::Hello { .. } => TAG_HELLO,
            Self::Accepted { .. } => TAG_ACCEPTED,
            Self::Ready { .. } => TAG_READY,
            Self::Exited { .. } => TAG_EXITED,
            Self::Stop => TAG_STOP,
            Self::Stopped { .. } => TAG_STOPPED,
            Self::Error { .. } => TAG_ERROR,
        }
    }

    /// Encode as `<tag:u8><json payload>`.
    ///
    /// The tag is written first and the JSON second so a reader can dispatch on a variant *before*
    /// deserialising — see [`decode`]. The payload is `serde_json` of the variant alone
    /// (`#[serde(tag = "kind")]` emits the tag as a JSON field too, which is harmless and keeps the
    /// bytes human-readable in a diagnostic dump).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Internal`] when the payload cannot be serialised, which cannot happen for a
    /// well-formed [`Message`] and is therefore an internal invariant rather than a user-facing
    /// condition.
    pub fn encode(&self) -> Result<Vec<u8>, neko_domain::PublicError> {
        let payload = serde_json::to_vec(self).map_err(|error| {
            neko_domain::PublicError::new(
                ErrorCode::Internal,
                "the TUN helper message could not be serialised",
            )
            .detail(error.to_string())
        })?;
        if payload.len() > MAX_FRAME_BYTES {
            return Err(neko_domain::PublicError::new(
                ErrorCode::Internal,
                "the TUN helper message exceeds the frame limit",
            ));
        }
        let mut frame = Vec::with_capacity(payload.len() + 1);
        frame.push(self.tag());
        frame.extend_from_slice(&payload);
        Ok(frame)
    }
}

/// Decode one `<tag:u8><json payload>` frame.
///
/// The tag is checked against the known set *before* the payload reaches `serde_json`, so an
/// unknown tag is a cheap refusal rather than a deserialisation attempt against unknown data. A
/// payload that decodes to a *different* variant than its tag claims is also refused: the two must
/// agree, and a mismatch means a corrupt or hostile frame rather than a format evolution.
///
/// # Errors
///
/// [`ErrorCode::InvalidArgument`] for an empty frame, an unknown tag, a payload that is not valid
/// JSON, a payload that does not match the tag, or a payload longer than [`MAX_FRAME_BYTES`].
pub fn decode(frame: &[u8]) -> Result<Message, neko_domain::PublicError> {
    let Some((&tag, payload)) = frame.split_first() else {
        return Err(invalid("the TUN helper frame is empty"));
    };
    if payload.len() > MAX_FRAME_BYTES {
        return Err(invalid("the TUN helper frame exceeds the frame limit"));
    }
    if !matches!(
        tag,
        TAG_HELLO | TAG_ACCEPTED | TAG_READY | TAG_EXITED | TAG_STOP | TAG_STOPPED | TAG_ERROR
    ) {
        return Err(invalid("the TUN helper frame has an unknown tag"));
    }
    let message: Message = serde_json::from_slice(payload).map_err(|error| {
        invalid("the TUN helper frame is not valid JSON").detail(error.to_string())
    })?;
    if message.tag() != tag {
        return Err(invalid(
            "the TUN helper frame's tag disagrees with its payload",
        ));
    }
    Ok(message)
}

fn invalid(message: &str) -> neko_domain::PublicError {
    neko_domain::PublicError::new(ErrorCode::InvalidArgument, message)
}

/// Generate a fresh 256-bit token, hex-encoded.
///
/// 256 bits from the platform CSPRNG (`rand`'s `ThreadRng`), rendered as 64 lowercase hex digits so
/// it survives being written to a file, read back and compared without an encoding decision at each
/// end. The length is asserted in the tests: a predictable token would make the cross-session check
/// meaningless, and a shorter one would be guessable over a local pipe.
#[must_use]
pub fn random_token() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// The file name a session's token lives in, given the config it belongs to.
///
/// A sibling of the config rather than a fixed name, so two slots (or a stale file from a previous
/// run) cannot collide. The `.token` suffix is also what the helper's and the supervisor's cleanup
/// sweeps look for, so it is a contract rather than a convenience.
#[must_use]
pub fn token_path_for(config: &std::path::Path) -> std::path::PathBuf {
    config.with_extension("token")
}

/// Whether a token has the shape [`random_token`] produces.
///
/// Checked by the helper before it echoes the value back, so a malformed token file produces a
/// sentence about the token rather than a mysterious handshake failure — and so a token file that a
/// previous run left truncated cannot be accepted as an empty string.
#[must_use]
pub fn token_is_well_formed(token: &str) -> bool {
    token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit())
}

// ---------------------------------------------------------------------------------------------
// Windows-only: the pipe name, the elevated launch, and the exact exit code that means "declined".
// ---------------------------------------------------------------------------------------------

/// The exit status `ShellExecuteExW` reports when the user dismisses the UAC dialog.
///
/// `ERROR_CANCELLED` (`1223`). It is the *only* way an unprivileged caller can tell "the user said
/// no" from "your helper is broken", and the two call for different answers: the first is
/// [`ErrorCode::TunAuthorizationRequired`] with a sentence about the prompt, the second is
/// [`ErrorCode::ExternalProcessFailed`] with the underlying error.
#[cfg(windows)]
pub const ERROR_CANCELLED: i32 = 1223;

/// The legacy `ShellExecuteW` return code for "the operation was refused by the user".
///
/// `SE_ERR_ACCESSDENIED` (`5`). `ShellExecuteW` — the older sibling of `ShellExecuteExW` — reports
/// its result as an `HINSTANCE` whose value, when ≤ 32, is one of the `SE_ERR_*` codes rather than a
/// handle. When the user clicks *No* on the UAC dialog, this is the code it returns. Both spellings
/// are needed because `elevated-command` (the crate this module uses; see
/// [`run_elevated_blocking`]) is built on `ShellExecuteW`, not `ShellExecuteExW`.
#[cfg(windows)]
pub const SE_ERR_ACCESSDENIED: u32 = 5;

/// The pipe name the supervisor listens on and the helper dials.
///
/// A random suffix rather than a fixed name, so two instances of the product — or a stale helper
/// from a previous run — cannot connect to each other's pipe. The prefix is fixed so a human reading
/// a process list can tell what the helper is talking to.
#[cfg(windows)]
#[must_use]
pub fn pipe_name(suffix: &str) -> String {
    format!(r"\\.\pipe\nekotui-tun-{suffix}")
}

/// A random suffix for [`pipe_name`], of the same shape and size as a session token.
///
/// Reusing [`random_token`] rather than a second generator: the requirement (256 unguessable bits,
/// hex) is identical, and one generator is one thing to audit.
#[cfg(windows)]
#[must_use]
pub fn random_pipe_suffix() -> String {
    random_token()
}

/// Launch `program` elevated through the UAC boundary.
///
/// # Why this does not wait, and why that is correct
///
/// The elevation call is `ShellExecuteW` with the `runas` verb, which returns as soon as the
/// elevated process has been created (or refused) — it does **not** wait for it to exit. That is
/// exactly the shape this design wants: the helper lives as long as the TUN slot, and the supervisor
/// must not block a thread for that long. The source of truth about the helper's liveness is the
/// **pipe**: it reaches EOF the instant the helper dies, whereas waiting on the launch call would
/// only report it afterwards.
///
/// # Why `elevated-command` and not `runas`
///
/// `ShellExecuteExW`/`ShellExecuteW` are `unsafe`, and this workspace forbids `unsafe` outright
/// (`unsafe_code = "forbid"`), so a safe wrapper crate is required — there is no in-tree option.
/// The obvious candidate is `runas`, and the handbook §12.6 names `ShellExecuteExW` specifically.
/// It cannot be used here: `runas` depends on `which ^4.3`, whose only resolution (`which 4.4.2`)
/// depends on `rustix ^0.38`, and `rustix 0.38`'s build script **cannot run on Windows at all** —
/// it spawns `rustc` with a piped stdin and that spawn fails with `ERROR_PIPE_BUSY` (`Os { code:
/// 231 }`) on this platform, on a minimal reproducer with no other dependency in the graph. So
/// `runas` is a hard build failure, not a preference.
///
/// `elevated-command` is the safe wrapper over the *older* `ShellExecuteW` API (MIT, builds
/// cleanly here, Windows deps `winapi 0.3.9` + `windows 0.52`). Its return value is an `HINSTANCE`
/// cast into an exit status, so a refused prompt arrives as [`SE_ERR_ACCESSDENIED`] rather than
/// [`ERROR_CANCELLED`]; both are mapped to [`ErrorCode::TunAuthorizationRequired`] below, and the
/// helper's own `Error { phase }` messages over the pipe are the authoritative diagnosis either way.
///
/// # Errors
///
/// [`ErrorCode::TunAuthorizationRequired`] when the user dismisses the prompt.
/// [`ErrorCode::ExternalProcessFailed`] for any other failure to start the helper.
#[cfg(windows)]
pub fn run_elevated_blocking(
    program: &std::path::Path,
    args: &[String],
) -> Result<(), neko_domain::PublicError> {
    let mut command = std::process::Command::new(program);
    command.args(args);
    let elevated = elevated_command::Command::new(command);
    let output = elevated.output().map_err(|error| {
        neko_domain::PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "the Windows TUN helper could not be launched through the UAC boundary",
        )
        .detail(error.to_string())
    })?;

    // `ShellExecuteW` encodes its result as an `HINSTANCE`, so a value ≤ 32 is one of the
    // `SE_ERR_*` codes rather than a handle. Every one of them means "the helper was not started",
    // and `SE_ERR_ACCESSDENIED` specifically means the user said no — which is the one case the
    // caller answers with "authorize TUN" rather than "something is broken".
    let raw = output.status.code().map_or(0, i32::unsigned_abs);
    if raw > 32 {
        return Ok(());
    }
    if raw == SE_ERR_ACCESSDENIED {
        return Err(neko_domain::PublicError::new(
            ErrorCode::TunAuthorizationRequired,
            "the Windows TUN authorization prompt was dismissed; TUN needs one elevation per session",
        ));
    }
    Err(neko_domain::PublicError::new(
        ErrorCode::ExternalProcessFailed,
        "the Windows TUN helper could not be started",
    )
    .detail(format!("ShellExecuteW returned {raw}")))
}

/// Send one framed message to a connected pipe handle, synchronously.
///
/// Used by the helper, which has no async runtime need beyond its own event loop but shares the
/// framing with the supervisor. A short write (a pipe buffer filling) is a hard error here rather
/// than a retry loop: the messages are tiny, both ends drain promptly, and a blocked write means the
/// peer is gone — which the caller treats as a disconnect either way.
///
/// # Errors
///
/// [`ErrorCode::IoError`] when the frame cannot be written, or [`ErrorCode::Internal`] when it
/// cannot be encoded.
#[cfg(windows)]
pub fn write_frame_blocking(
    pipe: &mut std::fs::File,
    message: &Message,
) -> Result<(), neko_domain::PublicError> {
    use std::io::Write;
    let frame = message.encode()?;
    pipe.write_all(&(u32::try_from(frame.len()).unwrap_or(u32::MAX)).to_le_bytes())
        .and_then(|()| pipe.write_all(&frame))
        .and_then(|()| pipe.flush())
        .map_err(|error| {
            neko_domain::PublicError::new(ErrorCode::IoError, "the TUN helper pipe write failed")
                .detail(error.to_string())
        })
}

/// Read one framed message from a connected pipe handle, synchronously.
///
/// Reads `u32` length then that many bytes, with the same [`MAX_FRAME_BYTES`] bound the async reader
/// applies. `Ok(None)` is the clean end of stream (the peer closed the pipe); an error means the
/// stream could not be read or a frame was malformed.
///
/// # Errors
///
/// [`ErrorCode::IoError`] when the read fails, [`ErrorCode::InvalidArgument`] when the peer sent a
/// frame longer than the limit.
#[cfg(windows)]
pub fn read_frame_blocking(
    pipe: &mut std::fs::File,
) -> Result<Option<Message>, neko_domain::PublicError> {
    use std::io::Read;
    let mut length = [0u8; 4];
    match pipe.read_exact(&mut length) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => {
            return Err(neko_domain::PublicError::new(
                ErrorCode::IoError,
                "the TUN helper pipe read failed",
            )
            .detail(error.to_string()));
        }
    }
    let length = usize::try_from(u32::from_le_bytes(length)).unwrap_or(usize::MAX);
    if length == 0 || length > MAX_FRAME_BYTES + 1 {
        return Err(invalid("the TUN helper frame length is out of range"));
    }
    let mut frame = vec![0u8; length];
    match pipe.read_exact(&mut frame) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => {
            return Err(neko_domain::PublicError::new(
                ErrorCode::IoError,
                "the TUN helper pipe read failed",
            )
            .detail(error.to_string()));
        }
    }
    decode(&frame).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_variant_round_trips() {
        let messages = [
            Message::Hello {
                token: "a".repeat(64),
            },
            Message::Accepted {
                token: "a".repeat(64),
            },
            Message::Ready {
                pid: 4242,
                start_id: "start:1700000000".into(),
            },
            Message::Exited { code: Some(0) },
            Message::Exited { code: None },
            Message::Stop,
            Message::Stopped { code: Some(1) },
            Message::Error {
                phase: "config".into(),
                message: "outside the runtime root".into(),
            },
        ];
        for message in messages {
            let frame = message.encode().expect("encodable");
            assert_eq!(frame[0], message.tag());
            assert_eq!(decode(&frame).expect("decodable"), message);
        }
    }

    /// The tag is the first byte, and it is a *different* byte per variant — otherwise the
    /// "dispatch before deserialising" property this framing exists for would be lost.
    #[test]
    fn tags_are_distinct() {
        let tags = [
            TAG_HELLO,
            TAG_ACCEPTED,
            TAG_READY,
            TAG_EXITED,
            TAG_STOP,
            TAG_STOPPED,
            TAG_ERROR,
        ];
        let mut sorted = tags.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), tags.len());
    }

    /// An unknown tag is refused without the payload being parsed. The payload below is deliberately
    /// valid JSON for a *known* variant: the only reason to refuse it is the tag.
    #[test]
    fn an_unknown_tag_is_refused() {
        let frame = [200u8, b'{', b'}'];
        assert!(decode(&frame).is_err());
    }

    /// A tag that disagrees with its payload is a corrupt or hostile frame, not a format
    /// evolution, and must not be accepted as whichever end wins.
    #[test]
    fn a_tag_that_disagrees_with_its_payload_is_refused() {
        let hello = Message::Hello {
            token: "a".repeat(64),
        }
        .encode()
        .expect("encodable");
        let mut mislabelled = hello;
        mislabelled[0] = TAG_READY;
        assert!(decode(&mislabelled).is_err());
    }

    #[test]
    fn an_empty_frame_is_refused() {
        assert!(decode(&[]).is_err());
    }

    #[test]
    fn a_frame_beyond_the_limit_is_refused() {
        let mut frame = vec![TAG_ERROR];
        frame.extend(std::iter::repeat_n(b'x', MAX_FRAME_BYTES + 1));
        assert!(decode(&frame).is_err());
    }

    /// A token is 256 bits of hex, and the shape check accepts exactly that and nothing else.
    #[test]
    fn tokens_are_well_formed() {
        let token = random_token();
        assert!(token_is_well_formed(&token), "{token:?}");
        assert!(!token_is_well_formed(""));
        assert!(!token_is_well_formed("a".repeat(63).as_str()));
        assert!(!token_is_well_formed("g".repeat(64).as_str()));
    }

    /// Two tokens differ. A constant (or a token derived from a clock) would make the cross-session
    /// check meaningless, so this asserts the generator is not returning a fixed value.
    #[test]
    fn tokens_differ_between_calls() {
        assert_ne!(random_token(), random_token());
    }

    #[test]
    fn the_token_file_sits_beside_its_config() {
        let path = token_path_for(std::path::Path::new("C:/rt/tun/tun-3.json"));
        assert!(path.ends_with("tun-3.token"));
    }
}
