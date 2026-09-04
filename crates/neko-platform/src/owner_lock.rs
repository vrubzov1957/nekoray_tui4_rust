use crate::{AppPaths, ProcessIdentity};
use neko_domain::{ErrorCode, InstanceId, PublicError};
use serde::{Deserialize, Serialize};
use std::io::Write;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnerKind {
    Daemon,
    EmbeddedTui,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OwnerRecord {
    pub schema: u32,
    pub instance_id: InstanceId,
    pub pid: u32,
    pub process_start_id: String,
    pub owner: OwnerKind,
    pub started_at_ms: i64,
}
#[derive(Debug)]
pub struct OwnerLock {
    path: std::path::PathBuf,
    pub record: OwnerRecord,
}

impl OwnerLock {
    pub fn acquire(
        paths: &AppPaths,
        owner: OwnerKind,
        instance_id: InstanceId,
    ) -> Result<Self, PublicError> {
        let path = paths.owner_file();
        let current = ProcessIdentity::current()?;
        let record = OwnerRecord {
            schema: 1,
            instance_id,
            pid: current.pid,
            process_start_id: current.start_id,
            owner,
            started_at_ms: now_ms(),
        };
        for attempt in 0..=1 {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            match options.open(&path) {
                Ok(mut file) => {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        file.set_permissions(std::fs::Permissions::from_mode(0o600))
                            .map_err(io_error)?;
                    }
                    let bytes = serde_json::to_vec_pretty(&record).map_err(|e| {
                        PublicError::new(ErrorCode::Internal, "owner lock serialization failed")
                            .detail(e.to_string())
                    })?;
                    file.write_all(&bytes).map_err(io_error)?;
                    file.sync_all().map_err(io_error)?;
                    return Ok(Self { path, record });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && attempt == 0 => {
                    let bytes = std::fs::read(&path).map_err(io_error)?;
                    let existing =
                        serde_json::from_slice::<OwnerRecord>(&bytes).map_err(|error| {
                            // Without runtime-journal evidence at this platform boundary we cannot
                            // prove that a malformed lock is stale. Fail safe instead of silently
                            // taking ownership next to a potentially live managed runtime.
                            PublicError::new(
                                ErrorCode::RuntimeOwnedElsewhere,
                                "runtime owner lock is malformed; refusing automatic takeover",
                            )
                            .detail(error.to_string())
                        })?;
                    if let Some(live) = ProcessIdentity::inspect(existing.pid)? {
                        if live.start_id == existing.process_start_id {
                            return Err(PublicError::new(
                                ErrorCode::RuntimeOwnedElsewhere,
                                format!("runtime is already owned by pid {}", existing.pid),
                            ));
                        }
                    }
                    let stale = path.with_extension(format!("stale.{}", now_ms()));
                    std::fs::rename(&path, stale).map_err(io_error)?;
                }
                Err(e) => return Err(io_error(e)),
            }
        }
        Err(PublicError::new(
            ErrorCode::RuntimeOwnedElsewhere,
            "could not acquire runtime owner lock",
        ))
    }
}
impl Drop for OwnerLock {
    fn drop(&mut self) {
        if let Ok(bytes) = std::fs::read(&self.path) {
            if serde_json::from_slice::<OwnerRecord>(&bytes)
                .is_ok_and(|r| r.instance_id == self.record.instance_id)
            {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }
}
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |v| i64::try_from(v.as_millis()).unwrap_or(i64::MAX))
}
fn io_error(err: std::io::Error) -> PublicError {
    PublicError::new(ErrorCode::IoError, "runtime owner lock operation failed")
        .detail(err.to_string())
}
