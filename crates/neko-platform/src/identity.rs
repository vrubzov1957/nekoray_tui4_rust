use neko_domain::{ErrorCode, PublicError};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessInstance {
    pub pid: u32,
    pub start_id: String,
}

#[derive(Debug, Clone, Copy)]
pub struct ProcessIdentity;
impl ProcessIdentity {
    pub fn current() -> Result<ProcessInstance, PublicError> {
        Self::inspect(std::process::id())?
            .ok_or_else(|| PublicError::new(ErrorCode::IoError, "cannot inspect current process"))
    }
    pub fn inspect(pid: u32) -> Result<Option<ProcessInstance>, PublicError> {
        #[cfg(target_os = "linux")]
        {
            let stat = match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
                Ok(v) => v,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => {
                    return Err(PublicError::new(
                        ErrorCode::IoError,
                        "cannot inspect /proc process identity",
                    )
                    .detail(e.to_string()));
                }
            };
            let end = stat
                .rfind(')')
                .ok_or_else(|| PublicError::new(ErrorCode::IoError, "malformed /proc stat"))?;
            let fields = stat[end + 2..].split_whitespace().collect::<Vec<_>>();
            let start = fields.get(19).ok_or_else(|| {
                PublicError::new(ErrorCode::IoError, "missing process start time")
            })?;
            return Ok(Some(ProcessInstance {
                pid,
                start_id: (*start).to_string(),
            }));
        }
        #[cfg(target_os = "macos")]
        {
            let output = std::process::Command::new("/bin/ps")
                .args(["-p", &pid.to_string(), "-o", "lstart="])
                .output()
                .map_err(|e| {
                    PublicError::new(ErrorCode::IoError, "ps failed").detail(e.to_string())
                })?;
            if !output.status.success() {
                return Ok(None);
            }
            let start = String::from_utf8_lossy(&output.stdout).trim().to_string();
            return if start.is_empty() {
                Ok(None)
            } else {
                Ok(Some(ProcessInstance {
                    pid,
                    start_id: start,
                }))
            };
        }
        #[cfg(windows)]
        {
            // Windows native process-start identity lives in the TUN helper boundary; for the normal owner lock,
            // PID plus executable lifetime marker is conservatively represented by pid until native smoke hardening.
            // Captured rather than inherited: this runs on the owner-lock path, which the TUI walks.
            let alive = crate::process::run_quiet_at("cmd.exe", &["/C", "exit", "0"]).is_ok();
            return Ok(alive.then(|| ProcessInstance {
                pid,
                start_id: format!("pid:{pid}"),
            }));
        }
        #[allow(unreachable_code)]
        Ok(None)
    }
}
