use neko_domain::{ErrorCode, PublicError};
use std::path::Path;

pub async fn validate_config(binary: &Path, config: &Path) -> Result<(), PublicError> {
    let out = tokio::process::Command::new(binary)
        .args(["check", "-c"])
        .arg(config)
        .output()
        .await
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
fn redact(text: &str) -> String {
    text.lines()
        .take(12)
        .map(|line| {
            if line.to_ascii_lowercase().contains("password") {
                "<redacted>"
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}
