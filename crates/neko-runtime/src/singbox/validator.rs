use neko_domain::{ErrorCode, PublicError};
use std::{path::Path, time::Duration};

const CHECK_TIMEOUT: Duration = Duration::from_secs(5);

pub async fn validate_config(binary: &Path, config: &Path) -> Result<(), PublicError> {
    let mut command = tokio::process::Command::new(binary);
    command.args(["check", "-c"]).arg(config).kill_on_drop(true);
    // `sing-box check` runs before every apply and every latency probe, so it is the spawn that would
    // flash the empty console window most often; see `neko_platform::process` for the flag. The async
    // command type re-exports `CommandExt`, so no import is needed here.
    #[cfg(windows)]
    command.creation_flags(neko_platform::process::console_hiding_flags());
    let output = command.output();
    let out = tokio::time::timeout(CHECK_TIMEOUT, output)
        .await
        .map_err(|_| PublicError::new(ErrorCode::Timeout, "sing-box check timed out"))?
        .map_err(|e| {
            PublicError::new(
                ErrorCode::ExternalProcessFailed,
                "failed to run sing-box check",
            )
            .detail(e.to_string())
        })?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr);
        Err(PublicError::new(
            ErrorCode::SingBoxCheckFailed,
            "sing-box rejected generated config",
        )
        .detail(redact(&stderr)))
    }
}

pub(crate) fn redact(text: &str) -> String {
    text.lines()
        .take(12)
        .map(|line| {
            let lower = line.to_ascii_lowercase();
            if ["password", "authorization", "uuid", "private_key", "token"]
                .iter()
                .any(|needle| lower.contains(needle))
            {
                "<redacted>"
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}
