//! The macOS daemon's control protocol (handbook §11.5; ADR-0029).
//!
//! `zapretd` is a system daemon, so the only way to drive it is its Unix-domain socket. The wire
//! format is upstream's, reproduced rather than invented: **one JSON object per line, request then
//! response, newline as the frame delimiter**, with exactly one request per connection. There is no
//! length prefix, so both sides cap the line and both sides set a deadline — a control socket that
//! can block forever is a control socket that can wedge the daemon.
//!
//! ```text
//! -> {"cmd":"use","args":{"name":"nekotui-0123456789abcdef"}}
//! <- {"ok":true,"data":{"strategy":"nekotui-0123456789abcdef","restarted":true}}
//! -> {"cmd":"start"}
//! <- {"ok":true,"data":{"running":true,"transport":"divert",…}}
//! <- {"ok":false,"error":"cannot load strategy: …"}
//! ```
//!
//! **`use` and `start` are not interchangeable**, and the difference is the whole reason both are
//! here. Upstream keeps `enabled` ("the user wants the datapath") apart from `running` ("it is
//! steering packets"); `start` sets the first and waits for the second, `stop` clears the first, and
//! `use` touches neither. So a datapath taken down by any `stop` stays down through any number of
//! `use` calls while the strategy reads as active. See [`ZapretCtlClient::start`].
//!
//! `use` takes the **name** of an installed strategy, not a path: upstream's `checkStrategyName`
//! refuses anything containing a separator or `..`, and then re-checks that the resolved document is
//! inside the daemon's own strategies directory. That confinement is deliberate — the socket is
//! reachable by every member of `admin`, so a path-taking `use` would make the root daemon read
//! whichever file that user named. See ADR-0029 §2 for the measurement and what follows from it.
//!
//! # Why this is not a wrapper around `zaprctl`
//!
//! ADR-0028 fetches `zaprctl` alongside the daemon, and upstream ships it as the human-facing CLI.
//! Using it as a runtime dependency would mean parsing another program's human output, losing every
//! error's type, and being unable to test the client without that program present. The protocol is
//! six commands long; speaking it directly costs less than wrapping it.
//!
//! # What is deliberately not modelled
//!
//! Upstream's `ctl` package defines sixteen commands and a dozen payload types (`list`, `stats`,
//! `doctor`, `selftest`, `hosts-apply`, `ipset`, `vpn`, `logtail`, …). Only the six this module
//! names are implemented, and each payload is a **subset** of the corresponding DTO with
//! `#[serde(default)]` on every field, so a daemon that grows a field does not break us and a field
//! we do not read is simply not declared. That is the whole reason the client is tolerant rather
//! than strict.

use neko_domain::{ErrorCode, PublicError};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Duration,
};

/// The largest request or response line accepted, in bytes. Upstream's own cap, kept because the
/// number is a property of the framing rather than of either side: a status response with a long
/// warning list is a few kilobytes, and a megabyte means a bug or somebody probing the socket.
pub const MAX_LINE: usize = 1 << 20;

/// The bound on a single request/response exchange. Upstream's default.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);

/// The command names. These are the only strings the two binaries have to agree on.
const CMD_STATUS: &str = "status";
const CMD_START: &str = "start";
const CMD_STOP: &str = "stop";
const CMD_USE: &str = "use";
const CMD_CAPS: &str = "caps";
const CMD_VERSION: &str = "version";

/// What the daemon reports about itself (`version`).
///
/// `binary` is not decoration: it is how a stale or swapped daemon is detected. Upstream's own
/// comment on the field says it exists so the CLI *"can tell a stale `/usr/local/libexec` copy from
/// the one just built"*, which is exactly the check §11.5 asks for and a version-string comparison
/// cannot perform.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ZapretdVersion {
    /// The daemon's build version.
    #[serde(default)]
    pub version: String,
    /// The daemon process id.
    #[serde(default)]
    pub pid: i64,
    /// The path of the running daemon's executable.
    #[serde(default)]
    pub binary: String,
}

/// What the daemon reports about the datapath (`status`).
///
/// A subset of upstream's `StatusData`. `running` is about the **datapath**, not the process — the
/// daemon can be up with nothing steering packets, which is the difference between "the strategy is
/// live" and "we are holding a socket".
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ZapretdStatus {
    /// The daemon's build version.
    #[serde(default)]
    pub version: String,
    /// The daemon process id.
    #[serde(default)]
    pub pid: i64,
    /// The datapath is active.
    #[serde(default)]
    pub running: bool,
    /// The transport in use (`divert`, `proxy`, …).
    #[serde(default)]
    pub transport: String,
    /// The strategy the daemon believes is active.
    ///
    /// This is the strategy's **own** `name` field from the document, not the name it was installed
    /// under, which is why it cannot be compared against the file name we chose. `strategy_path` is
    /// the field that can.
    #[serde(default)]
    pub strategy: String,
    /// The document the active strategy was loaded from.
    ///
    /// The one field that answers "is the daemon running the strategy *we* installed, or has
    /// somebody switched it with `zaprctl use`?". `strategy` cannot answer that: it is the
    /// document's own name, which two different documents may share.
    #[serde(default)]
    pub strategy_path: String,
    /// Ops the active transport cannot honour. Non-empty means the strategy is only partly live,
    /// which is the single most important thing a user has to be told.
    #[serde(default)]
    pub unsupported: Vec<String>,
    /// Anything the daemon could not do silently.
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// What the daemon's transport can do (`caps`).
///
/// A subset of upstream's `CapsData`. §11.5 names `caps` as one of the five commands, and this is
/// why: a user must never believe a fake-based strategy is active when the transport cannot inject
/// a single packet.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ZapretdCaps {
    /// The transport the daemon selected.
    #[serde(default)]
    pub transport: String,
    /// Why that transport and not another.
    #[serde(default)]
    pub reason: String,
    /// Synthetic packets can be put on the wire.
    #[serde(default)]
    pub inject: bool,
    /// TCP sequence numbers can be chosen.
    #[serde(default)]
    pub seq: bool,
    /// UDP is visible at all.
    #[serde(default)]
    pub udp: bool,
    /// The capabilities the transport lacks.
    #[serde(default)]
    pub unsupported: Vec<String>,
}

/// What the daemon did with `use` (§11.5).
///
/// A subset of upstream's `UseData`. `restarted` is the field that makes activation observable: the
/// daemon switches the strategy in place when the steered port window is unchanged and restarts the
/// datapath when it is not, so "the new strategy is live" and "the new strategy takes effect when the
/// datapath restarts" are different answers that a caller must be able to tell apart.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ZapretdUse {
    /// The name of the strategy that is now active.
    #[serde(default)]
    pub strategy: String,
    /// The document the daemon resolved the name to, inside its own strategies directory.
    #[serde(default)]
    pub path: String,
    /// The datapath was restarted, rather than switched in place.
    #[serde(default)]
    pub restarted: bool,
    /// Ops the running transport cannot honour. Non-empty means the strategy is only partly live.
    #[serde(default)]
    pub unsupported: Vec<String>,
    /// Anything the daemon could not do silently.
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// A control-socket client.
///
/// Every method opens a **new** connection, which is upstream's own stateless pattern
/// (`internal/ctl/client.go`) reproduced on purpose: a persistent connection would need
/// reconnect logic, and the daemon is restarted by launchd without telling anybody.
#[derive(Debug, Clone)]
pub struct ZapretCtlClient {
    socket_path: PathBuf,
    timeout: Duration,
}

impl ZapretCtlClient {
    /// A client for the socket at `socket_path`.
    #[must_use]
    pub fn new(socket_path: impl Into<PathBuf>) -> Self {
        Self {
            socket_path: socket_path.into(),
            timeout: DEFAULT_TIMEOUT,
        }
    }

    /// A client with a different deadline.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The socket this client talks to.
    #[must_use]
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Ask the daemon what it is.
    ///
    /// # Errors
    ///
    /// As [`Self::call`].
    pub async fn version(&self) -> Result<ZapretdVersion, PublicError> {
        self.call(CMD_VERSION, None).await
    }

    /// Ask the daemon about the datapath.
    ///
    /// # Errors
    ///
    /// As [`Self::call`].
    pub async fn status(&self) -> Result<ZapretdStatus, PublicError> {
        self.call(CMD_STATUS, None).await
    }

    /// Ask the daemon what its transport can do.
    ///
    /// # Errors
    ///
    /// As [`Self::call`].
    pub async fn caps(&self) -> Result<ZapretdCaps, PublicError> {
        self.call(CMD_CAPS, None).await
    }

    /// Tell the daemon to activate the installed strategy called `name`.
    ///
    /// `name` is a bare name, not a path, because that is what the daemon accepts — see the module
    /// docs. The name is validated here with the same rule the daemon applies, so a wiring bug
    /// reports itself as `InvalidArgument` naming the offending character rather than as a daemon
    /// error saying the argument "looks like a path".
    ///
    /// The reply is returned rather than discarded: `unsupported` is the daemon's list of the ops the
    /// running transport cannot honour, which is the single most important thing a caller has to
    /// tell the user about an activation, and `warnings` carries the rest.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidArgument`] for a name the daemon would refuse, and otherwise as
    /// [`Self::call`].
    pub async fn use_strategy(&self, name: &str) -> Result<ZapretdUse, PublicError> {
        if name.is_empty()
            || name.contains('/')
            || name.contains('\\')
            || name.contains("..")
            || Path::new(name).is_absolute()
        {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                format!("{name:?} is not a strategy name the daemon would accept"),
            )
            .detail(
                "`use` takes the name of an installed strategy; the daemon refuses a name containing \
                 a path separator or `..`, and refuses a path outright",
            ));
        }
        let mut args = BTreeMap::new();
        args.insert("name".to_owned(), name.to_owned());
        self.call(CMD_USE, Some(args)).await
    }

    /// Bring the datapath up, and report the status the daemon answers with.
    ///
    /// **`use` is not `start`.** Upstream keeps two flags and only one of them is about traffic:
    /// `enabled` means "the user wants the datapath", `running` means "it is steering packets".
    /// `start` sets `enabled` and then waits for `running` — its own budget is 12 s, and a datapath
    /// that has not come up in that long is failing rather than slow, so the failure names the
    /// reason instead of timing out. `stop` clears `enabled`. `use` touches **neither**, and says so
    /// in its own reply:
    ///
    /// ```text
    /// -> {"cmd":"use","args":{"name":"nekotui-active"}}
    /// <- {"ok":true,"data":{"strategy":"general-alt9","restarted":false,
    ///      "warnings":["the datapath is not running, so this takes effect when it starts"]}}
    /// ```
    ///
    /// So a datapath taken down by any `stop` — ours, the user's `zaprctl stop`, or a session that
    /// ended badly — stays down through any number of `use` calls while the strategy reads as
    /// active. That is the state this method exists to get out of, and it is why an activation sends
    /// `use` **and** `start` rather than `use` alone.
    ///
    /// Idempotent: upstream returns immediately when the datapath is already enabled and running, so
    /// this is sent on every activation rather than guarded by a preceding `status` — a guard would
    /// be a second round trip that could only ever agree with the answer this call already returns.
    ///
    /// The reply is the **whole status**, not an acknowledgement, which is why this returns
    /// [`ZapretdStatus`]: an activation learns the transport, the pid and the unsupported-op list
    /// from this one reply, with no follow-up read.
    ///
    /// No transport is requested. Upstream accepts `auto`/`divert`/`proxy` here, but the daemon's
    /// own capability probe is what chose `auto` in the first place, and asking for a specific
    /// transport from this layer would mean second-guessing a probe this layer did not run. The
    /// choice it makes is reported back in `status.transport`.
    ///
    /// # Errors
    ///
    /// As [`Self::call`], plus [`ErrorCode::ExternalProcessFailed`] when the daemon answers
    /// `ok:false` because the datapath did not come up — the daemon's own message, which names the
    /// underlying reason, is carried as the detail rather than paraphrased.
    pub async fn start(&self) -> Result<ZapretdStatus, PublicError> {
        self.call(CMD_START, None).await
    }

    /// Tell the daemon to stop the datapath.
    ///
    /// Clears `enabled` and flushes the steering anchor, so "stopped" means "no rule of ours is in
    /// the way" even if the transport's own cleanup failed. See [`Self::start`] for why the flag it
    /// clears is the one that makes a later `use` insufficient on its own.
    ///
    /// # Errors
    ///
    /// As [`Self::call`].
    pub async fn stop(&self) -> Result<(), PublicError> {
        let _: serde_json::Value = self.call(CMD_STOP, None).await?;
        Ok(())
    }

    /// Send one command and decode its payload.
    ///
    /// # Errors
    ///
    /// * [`ErrorCode::ZapretEngineUnavailable`] when nothing is listening — the daemon is not
    ///   installed, not started, or has just been restarted by launchd.
    /// * [`ErrorCode::PermissionDenied`] when the kernel refuses the connection, which is what the
    ///   socket's `0660 root:admin` mode produces for a caller outside the admin group.
    /// * [`ErrorCode::Timeout`] when the daemon accepts the connection and then says nothing.
    /// * [`ErrorCode::IoError`] for any other transport failure.
    /// * [`ErrorCode::ExternalProcessFailed`] when the daemon answers `ok:false`; the daemon's own
    ///   message is carried as the detail rather than paraphrased.
    /// * [`ErrorCode::ApiIncompatible`] when the response is not the shape this protocol defines,
    ///   which is what a foreign daemon on our socket would produce.
    async fn call<T: for<'de> Deserialize<'de>>(
        &self,
        cmd: &'static str,
        args: Option<BTreeMap<String, String>>,
    ) -> Result<T, PublicError> {
        let request = Request { cmd, args };
        let mut line = serde_json::to_string(&request).map_err(|error| {
            PublicError::new(ErrorCode::Internal, "the ctl request could not be encoded")
                .detail(error.to_string())
        })?;
        line.push('\n');

        let stream = tokio::time::timeout(self.timeout, self.connect())
            .await
            .map_err(|_| timeout_error(cmd, &self.socket_path))?
            .map_err(|error| connect_error(&error, &self.socket_path))?;

        let response = tokio::time::timeout(self.timeout, self.exchange(stream, line.as_bytes()))
            .await
            .map_err(|_| timeout_error(cmd, &self.socket_path))??;

        if !response.ok {
            return Err(PublicError::new(
                ErrorCode::ExternalProcessFailed,
                format!("the zapret daemon refused `{cmd}`"),
            )
            .detail(if response.error.is_empty() {
                "the daemon reported a failure without a reason".to_owned()
            } else {
                response.error
            }));
        }

        let data = response.data.unwrap_or(serde_json::Value::Null);
        serde_json::from_value(data).map_err(|error| {
            PublicError::new(
                ErrorCode::ApiIncompatible,
                format!("the zapret daemon's `{cmd}` reply is not the shape this build expects"),
            )
            .detail(error.to_string())
        })
    }

    async fn connect(&self) -> std::io::Result<tokio::net::UnixStream> {
        tokio::net::UnixStream::connect(&self.socket_path).await
    }

    async fn exchange(
        &self,
        mut stream: tokio::net::UnixStream,
        request: &[u8],
    ) -> Result<Response, PublicError> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        stream.write_all(request).await.map_err(io_error)?;
        stream.flush().await.map_err(io_error)?;
        // Half-close so a daemon that reads to EOF is not left waiting for a frame that never comes.
        let _ = stream.shutdown().await;

        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        let read = reader.read_line(&mut line).await.map_err(io_error)?;
        if read == 0 {
            return Err(PublicError::new(
                ErrorCode::ApiIncompatible,
                "the zapret daemon closed the connection without answering",
            ));
        }
        if line.len() > MAX_LINE {
            return Err(PublicError::new(
                ErrorCode::ApiIncompatible,
                "the zapret daemon's reply is longer than this protocol allows",
            )
            .detail(format!("{read} bytes read, cap is {MAX_LINE}")));
        }
        serde_json::from_str(&line).map_err(|error| {
            PublicError::new(
                ErrorCode::ApiIncompatible,
                "the zapret daemon's reply is not JSON-lines",
            )
            .detail(error.to_string())
        })
    }
}

/// One command invocation. `args` is a flat string map so the wire format never has to change when
/// a command grows an option — upstream's own design, kept for the same reason.
#[derive(Debug, Serialize)]
struct Request {
    cmd: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    args: Option<BTreeMap<String, String>>,
}

/// One reply. Exactly one of `error`/`data` is meaningful when `ok` is set.
#[derive(Debug, Deserialize)]
struct Response {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    error: String,
    #[serde(default)]
    data: Option<serde_json::Value>,
}

fn connect_error(error: &std::io::Error, socket: &Path) -> PublicError {
    use std::io::ErrorKind;
    match error.kind() {
        ErrorKind::PermissionDenied => PublicError::new(
            ErrorCode::PermissionDenied,
            "this account may not use the zapret daemon's control socket",
        )
        .detail(format!(
            "{} is owned root:admin with mode 0660; ask an administrator to add this account to the admin group",
            socket.display()
        )),
        ErrorKind::NotFound | ErrorKind::ConnectionRefused => PublicError::new(
            ErrorCode::ZapretEngineUnavailable,
            "the zapret daemon is not answering",
        )
        .detail(format!(
            "nothing is listening on {}; install the daemon and let launchd start it",
            socket.display()
        )),
        _ => PublicError::new(ErrorCode::IoError, "cannot reach the zapret daemon")
            .detail(format!("{}: {error}", socket.display())),
    }
}

fn timeout_error(cmd: &str, socket: &Path) -> PublicError {
    PublicError::new(
        ErrorCode::Timeout,
        format!("the zapret daemon did not answer `{cmd}` in time"),
    )
    .detail(format!(
        "no reply on {} within the deadline",
        socket.display()
    ))
}

#[allow(clippy::needless_pass_by_value)]
fn io_error(error: std::io::Error) -> PublicError {
    PublicError::new(ErrorCode::IoError, "the zapret control connection failed")
        .detail(error.to_string())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    /// A one-shot stand-in for `zapretd`: accept one connection, read one line, write `reply`.
    async fn serve_once(path: &Path, reply: &str) -> tokio::task::JoinHandle<String> {
        let _ = std::fs::remove_file(path);
        let listener = tokio::net::UnixListener::bind(path).expect("bind");
        let reply = reply.to_owned();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accept");
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            let _ = reader.read_line(&mut line).await;
            let mut stream = reader.into_inner();
            let _ = stream.write_all(reply.as_bytes()).await;
            let _ = stream.write_all(b"\n").await;
            let _ = stream.flush().await;
            line
        })
    }

    fn socket_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nekotui-ctl-{name}-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        dir.join("ctl.sock")
    }

    #[tokio::test]
    async fn version_reads_the_daemons_own_report() {
        let path = socket_path("version");
        let server = serve_once(
            &path,
            r#"{"ok":true,"data":{"version":"v0.2.0","go":"go1.26.3","pid":4242,"binary":"/usr/local/libexec/zapretd"}}"#,
        )
        .await;
        let client = ZapretCtlClient::new(&path);
        let version = client.version().await.expect("version");
        assert_eq!(version.version, "v0.2.0");
        assert_eq!(version.pid, 4242);
        assert_eq!(version.binary, "/usr/local/libexec/zapretd");
        assert_eq!(server.await.expect("server"), "{\"cmd\":\"version\"}\n");
    }

    #[tokio::test]
    async fn status_reads_the_datapath_state_not_the_process_state() {
        let path = socket_path("status");
        let server = serve_once(
            &path,
            r#"{"ok":true,"data":{"version":"v0.2.0","pid":7,"running":true,"transport":"divert","strategy":"general","unsupported":["udplen"],"warnings":["ipset is empty"],"stats":{"pkts_in":9}}}"#,
        )
        .await;
        let client = ZapretCtlClient::new(&path);
        let status = client.status().await.expect("status");
        assert!(status.running);
        assert_eq!(status.transport, "divert");
        assert_eq!(status.strategy, "general");
        assert_eq!(status.unsupported, vec!["udplen".to_owned()]);
        assert_eq!(status.warnings, vec!["ipset is empty".to_owned()]);
        server.await.expect("server");
    }

    #[tokio::test]
    async fn start_is_the_command_that_brings_the_datapath_up() {
        // The assertion that matters is the command on the wire, not the reply: `use` and `start`
        // answer with the same status shape, so a regression that swapped one for the other would
        // still parse. `start` is the only one of the two that sets the daemon's `enabled` flag, so
        // it is the only one that can revive a datapath a `stop` took down.
        let path = socket_path("start");
        let server = serve_once(
            &path,
            r#"{"ok":true,"data":{"pid":7,"running":true,"transport":"divert","strategy":"general"}}"#,
        )
        .await;
        let client = ZapretCtlClient::new(&path);
        let status = client.start().await.expect("start");
        assert!(status.running);
        assert_eq!(status.transport, "divert");
        assert_eq!(server.await.expect("server"), "{\"cmd\":\"start\"}\n");
    }

    #[tokio::test]
    async fn a_datapath_that_did_not_come_up_carries_the_daemons_own_reason() {
        // Upstream waits 12s for the datapath and then reports why it never arrived. Paraphrasing
        // that into "the daemon refused `start`" would throw away the only diagnosis a user gets,
        // so the daemon's message has to survive as the detail.
        let path = socket_path("start-failed");
        let server = serve_once(
            &path,
            r#"{"ok":false,"error":"the datapath did not come up: pfctl: pf already enabled"}"#,
        )
        .await;
        let client = ZapretCtlClient::new(&path);
        let error = client.start().await.expect_err("must fail");
        assert_eq!(error.code, ErrorCode::ExternalProcessFailed);
        assert_eq!(
            error.detail.as_deref(),
            Some("the datapath did not come up: pfctl: pf already enabled")
        );
        server.await.expect("server");
    }

    #[tokio::test]
    async fn an_unknown_field_in_a_reply_is_not_an_error() {
        // The daemon is upstream's and grows fields between releases. A client that refused an
        // unknown key would break on every daemon upgrade; the subset is the point.
        let path = socket_path("unknown-field");
        let server = serve_once(
            &path,
            r#"{"ok":true,"extra":1,"data":{"running":true,"brand_new_field":{"a":1}}}"#,
        )
        .await;
        let client = ZapretCtlClient::new(&path);
        assert!(client.status().await.expect("status").running);
        server.await.expect("server");
    }

    #[tokio::test]
    async fn a_missing_field_in_a_reply_is_not_an_error() {
        let path = socket_path("missing-field");
        let server = serve_once(&path, r#"{"ok":true,"data":{}}"#).await;
        let client = ZapretCtlClient::new(&path);
        let status = client.status().await.expect("status");
        assert!(!status.running);
        assert!(status.unsupported.is_empty());
        server.await.expect("server");
    }

    #[tokio::test]
    async fn use_sends_the_strategy_name_as_a_named_argument() {
        let path = socket_path("use");
        let server = serve_once(
            &path,
            r#"{"ok":true,"data":{"strategy":"nekotui-0123456789abcdef","restarted":true}}"#,
        )
        .await;
        let client = ZapretCtlClient::new(&path);
        let reply = client
            .use_strategy("nekotui-0123456789abcdef")
            .await
            .expect("use");
        assert_eq!(reply.strategy, "nekotui-0123456789abcdef");
        assert!(reply.restarted);
        let sent = server.await.expect("server");
        assert_eq!(
            sent,
            "{\"cmd\":\"use\",\"args\":{\"name\":\"nekotui-0123456789abcdef\"}}\n"
        );
    }

    #[tokio::test]
    async fn the_use_reply_carries_the_ops_the_transport_cannot_honour() {
        // The reason `use` returns a payload at all: "activated, but the transport cannot honour two
        // of this strategy's ops" is not the same answer as "activated", and it is the one a user
        // needs before they conclude that the strategy works.
        let path = socket_path("use-unsupported");
        let server = serve_once(
            &path,
            r#"{"ok":true,"data":{"strategy":"general","path":"/Library/x/general.toml","restarted":false,"unsupported":["udplen","frag"],"warnings":["the datapath is not running"]}}"#,
        )
        .await;
        let client = ZapretCtlClient::new(&path);
        let reply = client.use_strategy("general").await.expect("use");
        assert_eq!(
            reply.unsupported,
            vec!["udplen".to_owned(), "frag".to_owned()]
        );
        assert_eq!(
            reply.warnings,
            vec!["the datapath is not running".to_owned()]
        );
        assert!(!reply.restarted);
        assert_eq!(reply.path, "/Library/x/general.toml");
        server.await.expect("server");
    }

    #[tokio::test]
    async fn a_name_the_daemon_would_refuse_is_refused_before_the_socket_is_touched() {
        // Nothing is listening on this path, so reaching the socket at all would produce a different
        // error. Refusing first is what proves the check is ours and not the daemon's — and it is the
        // check that keeps us from spending a password prompt on an install the daemon will reject.
        let client = ZapretCtlClient::new(socket_path("bad-use").join("missing.sock"));
        for bad in [
            "",
            "/tmp/nekotui/active-strategy.toml",
            "sub/dir",
            "..",
            "a..b",
        ] {
            let error = client.use_strategy(bad).await.expect_err("must refuse");
            assert_eq!(error.code, ErrorCode::InvalidArgument, "{bad:?}");
        }
    }

    #[tokio::test]
    async fn stop_sends_no_arguments() {
        let path = socket_path("stop");
        let server = serve_once(&path, r#"{"ok":true,"data":{"running":false}}"#).await;
        let client = ZapretCtlClient::new(&path);
        client.stop().await.expect("stop");
        assert_eq!(server.await.expect("server"), "{\"cmd\":\"stop\"}\n");
    }

    #[tokio::test]
    async fn caps_reports_what_the_transport_can_do() {
        let path = socket_path("caps");
        let server = serve_once(
            &path,
            r#"{"ok":true,"data":{"transport":"proxy","reason":"no divert","inject":false,"seq":false,"udp":false,"unsupported":["inject","seq"]}}"#,
        )
        .await;
        let client = ZapretCtlClient::new(&path);
        let caps = client.caps().await.expect("caps");
        assert_eq!(caps.transport, "proxy");
        assert!(!caps.inject);
        assert_eq!(
            caps.unsupported,
            vec!["inject".to_owned(), "seq".to_owned()]
        );
        server.await.expect("server");
    }

    #[tokio::test]
    async fn a_daemon_reported_failure_keeps_the_daemons_own_words() {
        let path = socket_path("refused");
        let server = serve_once(
            &path,
            r#"{"ok":false,"error":"cannot load strategy: fakes/x.bin does not exist"}"#,
        )
        .await;
        let client = ZapretCtlClient::new(&path);
        let error = client.stop().await.expect_err("must fail");
        assert_eq!(error.code, ErrorCode::ExternalProcessFailed);
        assert_eq!(
            error.detail.as_deref(),
            Some("cannot load strategy: fakes/x.bin does not exist")
        );
        server.await.expect("server");
    }

    #[tokio::test]
    async fn a_failure_without_a_reason_still_says_so() {
        let path = socket_path("no-reason");
        let server = serve_once(&path, r#"{"ok":false}"#).await;
        let client = ZapretCtlClient::new(&path);
        let error = client.stop().await.expect_err("must fail");
        assert_eq!(error.code, ErrorCode::ExternalProcessFailed);
        assert!(error.detail.unwrap().contains("without a reason"));
        server.await.expect("server");
    }

    #[tokio::test]
    async fn a_reply_that_is_not_json_is_api_incompatible() {
        // A foreign daemon on our socket is the case this guards: something answered, and it was not
        // ours. Treating that as a transport error would invite a retry loop against a stranger.
        let path = socket_path("not-json");
        let server = serve_once(&path, "<html>404</html>").await;
        let client = ZapretCtlClient::new(&path);
        let error = client.status().await.expect_err("must fail");
        assert_eq!(error.code, ErrorCode::ApiIncompatible);
        server.await.expect("server");
    }

    #[tokio::test]
    async fn a_payload_of_the_wrong_shape_is_api_incompatible() {
        let path = socket_path("wrong-shape");
        let server = serve_once(&path, r#"{"ok":true,"data":{"running":"yes"}}"#).await;
        let client = ZapretCtlClient::new(&path);
        let error = client.status().await.expect_err("must fail");
        assert_eq!(error.code, ErrorCode::ApiIncompatible);
        server.await.expect("server");
    }

    #[tokio::test]
    async fn a_connection_closed_without_an_answer_is_api_incompatible() {
        let path = socket_path("empty");
        let server = serve_once(&path, "").await;
        let client = ZapretCtlClient::new(&path);
        let error = client.status().await.expect_err("must fail");
        assert_eq!(error.code, ErrorCode::ApiIncompatible);
        server.await.expect("server");
    }

    #[tokio::test]
    async fn nothing_listening_is_reported_as_the_daemon_being_unavailable() {
        let path = socket_path("absent");
        let _ = std::fs::remove_file(&path);
        let client = ZapretCtlClient::new(&path);
        let error = client.status().await.expect_err("must fail");
        assert_eq!(error.code, ErrorCode::ZapretEngineUnavailable);
        assert!(error.detail.unwrap().contains("nothing is listening"));
    }

    #[tokio::test]
    async fn a_silent_daemon_times_out_rather_than_hanging() {
        let path = socket_path("silent");
        let _ = std::fs::remove_file(&path);
        let listener = tokio::net::UnixListener::bind(&path).expect("bind");
        let held = tokio::spawn(async move {
            // Accept and then say nothing at all, which is what a wedged daemon looks like.
            let (stream, _) = listener.accept().await.expect("accept");
            tokio::time::sleep(Duration::from_secs(30)).await;
            drop(stream);
        });
        let client = ZapretCtlClient::new(&path).with_timeout(Duration::from_millis(150));
        let error = client.status().await.expect_err("must fail");
        assert_eq!(error.code, ErrorCode::Timeout);
        held.abort();
    }

    #[tokio::test]
    async fn an_overlong_reply_is_refused_rather_than_buffered() {
        let path = socket_path("overlong");
        let huge = format!(
            "{{\"ok\":true,\"data\":{{\"strategy\":\"{}\"}}}}",
            "x".repeat(MAX_LINE + 64)
        );
        let server = serve_once(&path, &huge).await;
        let client = ZapretCtlClient::new(&path);
        let error = client.status().await.expect_err("must fail");
        assert_eq!(error.code, ErrorCode::ApiIncompatible);
        server.await.expect("server");
    }

    #[tokio::test]
    async fn each_call_opens_its_own_connection() {
        // Upstream's own stateless pattern, reproduced on purpose: a persistent connection would
        // need reconnect logic, and launchd restarts the daemon without telling anybody.
        let path = socket_path("per-call");
        let _ = std::fs::remove_file(&path);
        let listener = tokio::net::UnixListener::bind(&path).expect("bind");
        let server = tokio::spawn(async move {
            let mut seen = 0;
            for _ in 0..2 {
                let (stream, _) = listener.accept().await.expect("accept");
                seen += 1;
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                let _ = reader.read_line(&mut line).await;
                let mut stream = reader.into_inner();
                let _ = stream.write_all(b"{\"ok\":true,\"data\":{}}\n").await;
                let _ = stream.flush().await;
            }
            seen
        });
        let client = ZapretCtlClient::new(&path);
        client.status().await.expect("first");
        client.status().await.expect("second");
        assert_eq!(server.await.expect("server"), 2);
    }

    #[test]
    fn the_cap_is_upstreams() {
        assert_eq!(MAX_LINE, 1024 * 1024);
        assert_eq!(DEFAULT_TIMEOUT, Duration::from_secs(15));
    }
}
