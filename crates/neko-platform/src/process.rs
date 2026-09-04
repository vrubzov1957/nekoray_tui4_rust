use neko_domain::{ErrorCode, PublicError};
use std::{
    path::Path,
    process::{Child, Command, Stdio},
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
