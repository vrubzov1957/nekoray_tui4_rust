use crate::{AppPaths, ProcessIdentity};
use neko_domain::{ErrorCode, InstanceId, PublicError};
use serde::{Deserialize, Serialize};
use std::io::Write;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnerKind {
    Daemon,
    EmbeddedTui,
    /// A one-shot `nekotui zapret` command that owns the runtime for the duration of one operation.
    ///
    /// It takes the lock for the same reason the other two do: the raw tier is a single engine per
    /// machine, so a command that brings it up must not do so behind a running TUI's back. The
    /// variant exists rather than reusing [`Self::EmbeddedTui`] because the record is a diagnostic —
    /// a user who finds `owner.json` claiming an embedded TUI when no TUI is running would be
    /// reading a lie.
    ZapretCli,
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
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(mut file) => {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        file.set_permissions(std::fs::Permissions::from_mode(0o600))
                            .map_err(|error| io_error(&error))?;
                    }
                    let bytes = serde_json::to_vec_pretty(&record).map_err(|e| {
                        PublicError::new(ErrorCode::Internal, "owner lock serialization failed")
                            .detail(e.to_string())
                    })?;
                    file.write_all(&bytes).map_err(|error| io_error(&error))?;
                    file.sync_all().map_err(|error| io_error(&error))?;
                    return Ok(Self { path, record });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && attempt == 0 => {
                    if let Some(existing) = live_owner_excluding(paths, current.pid)? {
                        return Err(PublicError::new(
                            ErrorCode::RuntimeOwnedElsewhere,
                            format!("runtime is already owned by pid {}", existing.pid),
                        ));
                    }
                    let stale = path.with_extension(format!("stale.{}", now_ms()));
                    std::fs::rename(&path, stale).map_err(|error| io_error(&error))?;
                }
                Err(e) => return Err(io_error(&e)),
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
        if let Ok(bytes) = std::fs::read(&self.path)
            && serde_json::from_slice::<OwnerRecord>(&bytes)
                .is_ok_and(|r| r.instance_id == self.record.instance_id)
        {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// The record of a **live** process that owns this installation's runtime, other than the caller.
///
/// One question, two callers, and they are the reason it is a function rather than two inline tests.
/// [`OwnerLock::acquire`] asks it to decide whether a record it found is a real owner it must refuse
/// or a stale one it may take over. The WARP actor's start-up sweep asks it *before* it kills a
/// recorded sidecar — because that sweep's own test for "is this ours?" is a `ProcessIdentity` match
/// on a pid file, and a pid file cannot tell an orphan from the sidecar of a **live sibling** process
/// (a daemon, or the TUI this one was started beside). The second process to start would match the
/// first one's record and kill a working tunnel; the owner record is the fact that separates the two
/// cases, so it is what gets read.
///
/// `Ok(None)` therefore means "nobody else is holding this installation": there is no record, or it is
/// unreadable, or it names the caller, or the pid is gone, or the pid has been recycled by a process
/// that is not us.
///
/// The `Err` arm is the one a destructive caller has to respect. When the platform cannot say whether
/// a recorded pid is alive — the identity query shells out, and that can be refused — the honest
/// answer is not "no". A caller about to kill something must read "the question was not answered" as
/// a reason not to.
///
/// # Errors
///
/// Whatever the identity query reports for a recorded pid.
pub fn live_owner_excluding(
    paths: &AppPaths,
    caller_pid: u32,
) -> Result<Option<OwnerRecord>, PublicError> {
    let Ok(bytes) = std::fs::read(paths.owner_file()) else {
        return Ok(None);
    };
    let Ok(record) = serde_json::from_slice::<OwnerRecord>(&bytes) else {
        return Ok(None);
    };
    if record.pid == caller_pid {
        return Ok(None);
    }
    match ProcessIdentity::inspect(record.pid)? {
        Some(live) if live.start_id == record.process_start_id => Ok(Some(record)),
        _ => Ok(None),
    }
}
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |v| i64::try_from(v.as_millis()).unwrap_or(i64::MAX))
}
fn io_error(err: &std::io::Error) -> PublicError {
    PublicError::new(ErrorCode::IoError, "runtime owner lock operation failed")
        .detail(err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_paths(label: &str) -> (AppPaths, std::path::PathBuf) {
        let root =
            std::env::temp_dir().join(format!("nekotui-owner-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = AppPaths {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            state_dir: root.join("state"),
            runtime_dir: root.join("runtime"),
            log_dir: root.join("logs"),
        };
        std::fs::create_dir_all(&paths.runtime_dir).expect("create the runtime directory");
        (paths, root)
    }

    fn record(pid: u32, start_id: &str) -> OwnerRecord {
        OwnerRecord {
            schema: 1,
            instance_id: InstanceId::new(),
            pid,
            process_start_id: start_id.to_owned(),
            owner: OwnerKind::EmbeddedTui,
            started_at_ms: 0,
        }
    }

    fn write_record(paths: &AppPaths, record: &OwnerRecord) {
        std::fs::write(
            paths.owner_file(),
            serde_json::to_vec(record).expect("serialize"),
        )
        .expect("write the owner record");
    }

    /// Nothing on disk is nobody, so the caller may proceed.
    #[test]
    fn no_record_is_no_foreign_owner() {
        let (paths, root) = scratch_paths("none");
        assert!(
            live_owner_excluding(&paths, 1)
                .expect("no query is needed")
                .is_none()
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// A record this build cannot read is absent, not a refusal — the reading `acquire` already
    /// gives the same bytes, and the reason is the same: a file somebody else wrote is a stale file.
    #[test]
    fn an_unreadable_record_is_no_foreign_owner() {
        let (paths, root) = scratch_paths("malformed");
        std::fs::write(paths.owner_file(), b"not json").expect("write");
        assert!(
            live_owner_excluding(&paths, 1)
                .expect("no query is needed")
                .is_none()
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// **The short-circuit the WARP sweep depends on.** A record naming the *caller* is the caller's
    /// own lock, not a sibling holding the installation, so it must answer `None` **without asking the
    /// platform** — and that is what makes this assertion meaningful in both directions: the caller's
    /// pid is trivially alive, so an implementation that consulted the identity query would answer
    /// `Some` here (or an `Err`, where `/bin/ps` cannot be run), and either one fails the assertion.
    #[test]
    fn the_callers_own_record_is_not_a_foreign_owner() {
        let (paths, root) = scratch_paths("own-pid");
        write_record(
            &paths,
            &record(std::process::id(), "a start id nobody can match"),
        );
        assert!(
            live_owner_excluding(&paths, std::process::id())
                .expect("the caller short-circuits")
                .is_none()
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// A live process that is not the caller, holding the identity its own record claims, is the
    /// answer the sweep defers to. pid 1 is the one process that is never the caller and is always
    /// there — the same dependency on the platform's own query that the two `identity` tests have.
    #[cfg(unix)]
    #[test]
    fn a_live_foreign_process_is_reported() {
        let (paths, root) = scratch_paths("live-foreign");
        let live = ProcessIdentity::inspect(1)
            .expect("the query itself succeeds")
            .expect("pid 1 exists");
        write_record(&paths, &record(live.pid, &live.start_id));
        let found = live_owner_excluding(&paths, std::process::id())
            .expect("the query itself succeeds")
            .expect("pid 1 is alive and is not the caller");
        assert_eq!(found.pid, 1);
        let _ = std::fs::remove_dir_all(root);
    }

    /// The record claims an identity the live process does not have, which is what a recycled pid
    /// looks like: the number is taken, but not by the process that wrote the file.
    #[cfg(unix)]
    #[test]
    fn a_recycled_pid_is_no_foreign_owner() {
        let (paths, root) = scratch_paths("recycled");
        write_record(&paths, &record(1, "a start id pid 1 does not have"));
        assert!(
            live_owner_excluding(&paths, std::process::id())
                .expect("the query itself succeeds")
                .is_none()
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
