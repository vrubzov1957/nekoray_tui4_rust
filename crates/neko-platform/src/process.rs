use neko_domain::{ErrorCode, PublicError};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    path::Path,
    process::{Child, Command, Output, Stdio},
};

pub fn spawn_exact(executable: &Path, args: &[&str]) -> Result<Child, PublicError> {
    Command::new(executable)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            PublicError::new(
                ErrorCode::ExternalProcessFailed,
                "failed to spawn external process",
            )
            .detail(e.to_string())
        })
}

/// Run a child to completion **without ever touching this process's terminal**.
///
/// # Why this exists rather than `Command::status()`
///
/// `status()` leaves the child's stdout and stderr inherited, which is right for a command-line tool and
/// wrong for everything in this product: the TUI renders on the alternate screen with raw mode on, so a
/// single byte a child writes lands *inside* the frame. The frame scrolls, the diff repaint then draws
/// against a shifted buffer, and the layout comes apart — rows duplicate, the header is lost and the
/// server list appears where the hotkey bar was. That was a reported defect with a reproducible author:
/// `launchctl print gui/501/app.nekotui.nekotuid` answers a not-loaded job on **stderr**
/// (`Could not find service … in domain for user gui: 501`), and the service status poll runs it.
///
/// The same reasoning applies to a background thread. `sudo -n -v` on an expired lease prints
/// `sudo: a password is required`, and the lease keepalive runs it every sixty seconds — so the
/// terminal was being written to by a thread the user never asked for anything.
///
/// So this is the *only* way this crate runs a child for its own purposes: stdin is `/dev/null` (a child
/// must never be able to consume the user's keystrokes) and both output streams are captured. A caller
/// that needs the text gets it in the [`Output`]; a caller that does not still must not let the child
/// have the terminal.
///
/// # Errors
///
/// [`ErrorCode::ExternalProcessFailed`] when the child cannot be spawned at all. A non-zero exit status is
/// **not** an error here: the caller decides what a failure means, and several of them are routine
/// (probing whether a job is loaded is *supposed* to fail when it is not).
pub fn run_quiet<S: AsRef<OsStr>>(program: &Path, args: &[S]) -> Result<Output, PublicError> {
    run_quiet_with_env(program, args, &BTreeMap::new())
}

/// [`run_quiet`] with an explicit environment, for a caller that has one.
///
/// The environment is *added to* rather than replacing the inherited one, which is what the privileged
/// commands need: `SUDO_ASKPASS` has to reach `sudo` while `PATH` and `HOME` stay the user's.
///
/// # Errors
///
/// As [`run_quiet`].
pub fn run_quiet_with_env<S: AsRef<OsStr>>(
    program: &Path,
    args: &[S],
    env: &BTreeMap<String, String>,
) -> Result<Output, PublicError> {
    Command::new(program)
        .args(args)
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|error| {
            PublicError::new(
                ErrorCode::ExternalProcessFailed,
                format!("failed to execute {}", program.display()),
            )
            .detail(error.to_string())
        })
}

/// [`run_quiet`] for a program named as a string literal, which is how the platform tools are named here
/// (`/bin/launchctl`, `/usr/bin/systemctl`, …).
///
/// # Errors
///
/// As [`run_quiet`].
pub fn run_quiet_at<S: AsRef<OsStr>>(program: &str, args: &[S]) -> Result<Output, PublicError> {
    run_quiet(Path::new(program), args)
}

/// The stderr of a finished child, trimmed, for use as an error's `detail`.
///
/// `launchctl`, `systemctl` and `pfctl` all put their diagnosis on stderr and nothing on stdout, so a
/// failure that reported only the exit status would throw away the one sentence that says what went wrong.
/// This is the replacement for what the terminal used to show: the text is not discarded, it is *moved*
/// from the frame into the error the caller renders.
#[must_use]
pub fn stderr_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).trim().to_owned()
}
