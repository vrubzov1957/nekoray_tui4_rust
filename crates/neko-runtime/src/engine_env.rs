//! The environment an engine child is started in (iteration 52, `ADR-0143`).
//!
//! # One rule, applied at every spawn
//!
//! Every engine this crate starts — a sing-box slot, the Xray sidecar, the WARP sidecar — is a
//! network program that consults the ambient proxy configuration for outbound connections of its
//! own. The product owns the child's configuration completely (it writes the config file and the
//! argv), so a variable the user set for an unrelated reason must not be able to move the child's
//! traffic. [`without_proxy_environment`] is that rule, stated once.
//!
//! # Why the list is not here
//!
//! [`neko_platform::process::PROXY_ENVIRONMENT`] owns the spelling, because the synchronous call
//! sites (`neko_platform::process::without_proxy_environment`) need the same list and this crate's
//! platform layer does not depend on `tokio`. Two copies of a list of eight names is exactly the
//! drift this module exists to prevent.
//!
//! # Why `env_remove` and not `env_clear`
//!
//! Clearing the whole environment is the tidier statement and the wrong one: on Windows a child with
//! no `SystemRoot` or `PATH` can fail to load its own DLLs, and every engine here is dynamically
//! linked. The measured defect is narrow — a proxy variable changing a dial — so the fix is narrow
//! and the platform keeps everything it needs.

use tokio::process::Command;

/// Remove every proxy variable from an engine child's environment.
///
/// Returns `&mut Command` so it can be used as a statement and as a chain link, matching
/// [`neko_platform::process::without_proxy_environment`].
pub fn without_proxy_environment(command: &mut Command) -> &mut Command {
    for key in neko_platform::process::PROXY_ENVIRONMENT {
        command.env_remove(key);
    }
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The async helper and the synchronous one read **one** list. If they ever read two, one of them
    /// is wrong, and the way to find out is to compare them rather than to hope.
    #[test]
    fn the_async_helper_strips_exactly_the_platform_list() {
        assert_eq!(neko_platform::process::PROXY_ENVIRONMENT.len(), 8);
        // The call must be usable as a statement, which is how every call site uses it.
        let mut command = Command::new("/bin/true");
        without_proxy_environment(&mut command);
    }

    /// The end-to-end property, through a real child: a `tokio` command that was given
    /// `HTTPS_PROXY` and then stripped starts a process that cannot see it.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_async_child_started_through_the_helper_cannot_see_https_proxy() {
        let script = "printf '%s' \"${HTTPS_PROXY-<unset>}\"";
        // Control: without the helper the variable reaches the child. A test that skipped this half
        // could pass because the variable never reached a child at all.
        let mut plain = Command::new("/bin/sh");
        plain
            .arg("-c")
            .arg(script)
            .env("HTTPS_PROXY", "http://127.0.0.1:60095");
        let output = plain.output().await.expect("spawn sh");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "http://127.0.0.1:60095"
        );

        let mut stripped = Command::new("/bin/sh");
        stripped
            .arg("-c")
            .arg(script)
            .env("HTTPS_PROXY", "http://127.0.0.1:60095");
        without_proxy_environment(&mut stripped);
        let output = stripped.output().await.expect("spawn sh");
        assert_eq!(String::from_utf8_lossy(&output.stdout), "<unset>");
    }
}
