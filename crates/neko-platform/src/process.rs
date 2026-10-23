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
    let mut command = Command::new(program);
    command.args(args);
    command.envs(env);
    command.stdin(Stdio::null());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    // The callers of this helper include the Windows service layer (`schtasks`), and the
    // windowless daemon (`nekotuid-background`) is a parent with no console: without the flag every
    // one of those short-lived console children would be given a fresh, visible window — the
    // flashing the maintainer measured while the engine ran on the background service.
    no_console_window(&mut command);
    command.output().map_err(|error| {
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

/// Keep a spawned child from opening its own console window.
///
/// # Why this is needed on Windows and nowhere else
///
/// A Windows *console* application (`sing-box.exe`, `xray.exe`, a bundled tool) is given a console by
/// the loader the moment it starts: the process either inherits the parent's console or, if the parent
/// has none, **the kernel allocates a new one** — a real window, with a title bar, that appears on the
/// user's desktop. The TUI is exactly such a parent: it runs on the alternate screen with no console of
/// its own to pass down, so every `sing-box.exe` it starts flashes a console window that then sits there
/// empty (its stdout and stderr are redirected to pipes/files, so nothing is ever drawn in it), which is
/// both ugly and a way to steal focus and keystrokes mid-frame.
///
/// `CREATE_NO_WINDOW` (`0x0800_0000`) tells the loader to run the child without a console at all — the
/// child still starts, still gets valid `stdin`/`stdout`/`stderr` handles (the ones the caller supplied),
/// and simply has no window. It is the documented flag for exactly this case, and it is *not*
/// `DETACHED_PROCESS`: a detached child gets no inherited handles at all, which would break the pipe and
/// file redirection the supervisor relies on.
///
/// On Unix there is nothing to set — a `fork`/`exec` child inherits the terminal only through the file
/// descriptors the caller chose to keep, which are already narrowed to pipes or `/dev/null` — so the
/// function is a no-op there and every call site can stay platform-free.
pub fn no_console_window(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // `CREATE_NO_WINDOW`; the `windows` crate's constant is the same value, but taking it as a
        // literal keeps this module free of a Win32 dependency for one flag stable since Windows XP.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let _ = command;
    command
}

/// The environment variables an engine child must **not** inherit, because they silently change where
/// it dials.
///
/// # Why this list exists
///
/// Every engine this product starts is a network program, and two of the three (Go's `net/http` and
/// therefore `usque`, `xray` and `sing-box`'s helpers) consult the ambient proxy configuration when
/// they make an outbound connection of their own. That is a *user* convenience for a command-line
/// tool and a defect for a sidecar: the product owns the child's configuration completely — it writes
/// the config file, it writes the argv — and a variable the user set for an unrelated reason must not
/// be able to move the sidecar's traffic.
///
/// # The measurement that put it here
///
/// `usque`'s HTTP/2 transport is built with `http.ProxyFromEnvironment`
/// (`api/masque.go:235` in the pinned v4.2.1). On a host with `HTTPS_PROXY` set, `usque --http2`
/// dials the **proxy** instead of Cloudflare, the TLS handshake terminates somewhere that does not
/// hold the pinned key, and the engine reports
/// `x509: no valid chains built: remote endpoint has a different public key than what we trust in
/// config.json` — a message that names the WARP account and is about a proxy the user forgot about.
/// Measured on this machine: the same account fails with the variable set and connects without it.
///
/// # Why every spelling
///
/// Go reads `HTTPS_PROXY`/`https_proxy`, `HTTP_PROXY`/`http_proxy`, `NO_PROXY`/`no_proxy` and
/// `ALL_PROXY`/`all_proxy` on Unix and the upper-case forms on Windows. `NO_PROXY` is on the list
/// because it is a *modifier* of the same decision: a child that is told "these hosts bypass the
/// proxy" is a child whose dialling is still a function of the environment.
///
/// The list is a constant rather than a helper because this crate has no `tokio` and therefore cannot
/// hand out a `&mut tokio::process::Command`; the runtime applies it through
/// [`crate::process::without_proxy_environment`] for synchronous children and
/// `neko_runtime::engine_env::without_proxy_environment` for asynchronous ones. The spelling lives
/// here once, so the two cannot drift.
pub const PROXY_ENVIRONMENT: &[&str] = &[
    "HTTP_PROXY",
    "http_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
    "NO_PROXY",
    "no_proxy",
];

/// Remove [`PROXY_ENVIRONMENT`] from a synchronous child's environment.
///
/// `env_remove` rather than `env_clear`: clearing the whole environment is the tidier statement of
/// intent but it is not portable — on Windows a child with no `SystemRoot` or `PATH` can fail to load
/// its own DLLs, and every engine here is dynamically linked. Removing exactly the variables that
/// change a dial is the narrow fix for the measured defect and leaves everything a platform needs.
pub fn without_proxy_environment(command: &mut Command) -> &mut Command {
    for key in PROXY_ENVIRONMENT {
        command.env_remove(key);
    }
    command
}

/// The raw `CREATE_NO_WINDOW` flag value, for the call sites that drive a `tokio::process::Command`.
///
/// This crate does not depend on `tokio` (it is the synchronous platform layer, and several of its
/// callers are not async at all), so it cannot hand out a `&mut tokio::process::Command`. It hands out
/// the *value* instead, and the runtime applies it through the same
/// `std::os::windows::process::CommandExt::creation_flags` that [`no_console_window`] uses — the flag is
/// the contract, the setter is the caller's.
///
/// `0` on every non-Windows host, so an unconditional call is harmless and the caller needs no `cfg`.
#[must_use]
pub const fn console_hiding_flags() -> u32 {
    if cfg!(windows) { 0x0800_0000 } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Only the Unix tests below write shell probes, so the trait that builds their strings is
    /// imported where it is used rather than everywhere.
    #[cfg(unix)]
    use std::fmt::Write as _;

    /// A shell script that prints every name in [`PROXY_ENVIRONMENT`], or `<unset>` for the ones the
    /// child did not receive. Built from the constant, so a name added to the list is covered by this
    /// test the day it is added rather than the day someone remembers.
    #[cfg(unix)]
    fn probe_script() -> String {
        let mut script = String::new();
        for key in PROXY_ENVIRONMENT {
            let _ = writeln!(script, "printf '{key}=%s\\n' \"${{{key}-<unset>}}\"");
        }
        script
    }

    /// The control, and it comes first on purpose: a child that is **given** the variables sees them.
    ///
    /// Without this half the test below would pass on a machine where the shell never received the
    /// variables at all — which is a test that cannot fail, and therefore documentation.
    #[cfg(unix)]
    #[test]
    fn a_child_sees_the_proxy_variables_it_was_given() {
        let mut command = Command::new("/bin/sh");
        command.arg("-c").arg(probe_script());
        for key in PROXY_ENVIRONMENT {
            command.env(key, "http://127.0.0.1:60095");
        }
        let output = command.output().expect("spawn sh");
        let text = String::from_utf8_lossy(&output.stdout);
        for key in PROXY_ENVIRONMENT {
            assert!(
                text.contains(&format!("{key}=http://127.0.0.1:60095")),
                "{key} did not reach the child: {text}"
            );
        }
    }

    /// The property the engines depend on: after [`without_proxy_environment`], a child receives
    /// **none** of them, whatever the parent's environment says.
    #[cfg(unix)]
    #[test]
    fn a_child_that_was_stripped_receives_no_proxy_variable() {
        let mut command = Command::new("/bin/sh");
        command.arg("-c").arg(probe_script());
        for key in PROXY_ENVIRONMENT {
            command.env(key, "http://127.0.0.1:60095");
        }
        without_proxy_environment(&mut command);
        let output = command.output().expect("spawn sh");
        let text = String::from_utf8_lossy(&output.stdout);
        for key in PROXY_ENVIRONMENT {
            assert!(
                text.contains(&format!("{key}=<unset>")),
                "{key} still reached the child: {text}"
            );
        }
    }

    /// The list is the one Go reads, in both spellings. A missing spelling is a variable that still
    /// moves the sidecar, so the set is pinned rather than left to the caller's memory.
    #[test]
    fn the_list_covers_both_spellings_of_every_proxy_variable() {
        for name in ["HTTP", "HTTPS", "ALL", "NO"] {
            assert!(PROXY_ENVIRONMENT.contains(&format!("{name}_PROXY").as_str()));
            assert!(PROXY_ENVIRONMENT.contains(&format!("{}_proxy", name.to_lowercase()).as_str()));
        }
        assert_eq!(PROXY_ENVIRONMENT.len(), 8);
    }
}
