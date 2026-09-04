use crate::{plan::SlotPlan, singbox::validate_config};
use neko_domain::{ErrorCode, PublicError, RuntimeSlot};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    net::TcpStream,
    process::{Child, Command},
    task::JoinHandle,
};

#[derive(Debug)]
pub struct RunningSlot {
    pub slot: RuntimeSlot,
    pub pid: u32,
    pub hash: String,
    child: Child,
    _log_task: Option<JoinHandle<()>>,
    config_path: PathBuf,
}
impl RunningSlot {
    pub async fn start(binary: &Path, dir: &Path, plan: &SlotPlan) -> Result<Self, PublicError> {
        if plan.privileged {
            return Err(PublicError::new(
                ErrorCode::TunAuthorizationRequired,
                "TUN plan requires platform elevation; use SOCKS mode in this bootstrap build",
            ));
        }
        std::fs::create_dir_all(dir).map_err(io)?;
        let config_path =
            dir.join(format!("{:?}-{}.json", plan.slot, plan.generation).to_ascii_lowercase());
        let bytes = serde_json::to_vec_pretty(&plan.config).map_err(|e| {
            PublicError::new(ErrorCode::Internal, "runtime config serialization failed")
                .detail(e.to_string())
        })?;
        std::fs::write(&config_path, bytes).map_err(io)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o600))
                .map_err(io)?;
        }
        validate_config(binary, &config_path).await?;
        let mut child = Command::new(binary)
            .arg("run")
            .arg("-c")
            .arg(&config_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                PublicError::new(ErrorCode::ExternalProcessFailed, "failed to start sing-box")
                    .detail(e.to_string())
            })?;
        let pid = child.id().ok_or_else(|| {
            PublicError::new(
                ErrorCode::ExternalProcessFailed,
                "sing-box PID is unavailable",
            )
        })?;
        let log_task = child.stderr.take().map(|stderr| {
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    tracing::info!(target:"sing-box",message=%redact(&line));
                }
            })
        });
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        for listener in &plan.expected_listeners {
            loop {
                if TcpStream::connect(listener).await.is_ok() {
                    break;
                }
                if tokio::time::Instant::now() >= deadline {
                    let _ = child.kill().await;
                    return Err(PublicError::new(
                        ErrorCode::Timeout,
                        format!("sing-box did not bind {listener}"),
                    ));
                }
                if let Some(status) = child.try_wait().map_err(io)? {
                    return Err(PublicError::new(
                        ErrorCode::ExternalProcessFailed,
                        format!("sing-box exited during startup: {status}"),
                    ));
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
        Ok(Self {
            slot: plan.slot,
            pid,
            hash: plan.semantic_hash.clone(),
            child,
            _log_task: log_task,
            config_path,
        })
    }
    pub async fn stop(mut self) -> Result<(), PublicError> {
        let _ = self.child.start_kill();
        let _ = tokio::time::timeout(Duration::from_secs(5), self.child.wait()).await;
        let _ = std::fs::remove_file(&self.config_path);
        Ok(())
    }
}
fn io(e: std::io::Error) -> PublicError {
    PublicError::new(
        ErrorCode::IoError,
        "runtime filesystem/process operation failed",
    )
    .detail(e.to_string())
}
fn redact(line: &str) -> String {
    let lower = line.to_ascii_lowercase();
    if lower.contains("password") || lower.contains("authorization") || lower.contains("uuid") {
        "[sing-box redacted sensitive line]".into()
    } else {
        line.chars().take(500).collect()
    }
}
