use neko_domain::{ErrorCode, PublicError};
use serde::{Deserialize, Serialize};

/// The prefix a platform uses for a `start_id` that is **not** a creation time.
///
/// Only Windows produces it: a process whose creation time this user may not query (an elevated
/// one, an antivirus filter, a protected process) exists, but `GetProcessTimes` cannot be read for
/// it, so [`ProcessInstance`] reports `pid:<n>` instead of inventing a start time. The distinction
/// matters to every caller that compares identities: `pid:<n>` says *the number is taken*, never
/// *this is a different process*.
pub const UNVERIFIABLE_START_PREFIX: &str = "pid:";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessInstance {
    pub pid: u32,
    pub start_id: String,
}

impl ProcessInstance {
    /// Whether [`Self::start_id`] is a real creation-time reading rather than
    /// [`UNVERIFIABLE_START_PREFIX`]'s placeholder.
    ///
    /// A caller that has to decide *"is this the process I recorded?"* has three answers to give,
    /// not two: yes, no, and *"I cannot tell"*. A mismatch with a real creation time is the second
    /// — the pid was recycled — while a mismatch with the placeholder is the third, and the two
    /// authorize opposite actions.
    #[must_use]
    pub fn identity_is_verifiable(&self) -> bool {
        !self.start_id.starts_with(UNVERIFIABLE_START_PREFIX)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ProcessIdentity;
impl ProcessIdentity {
    pub fn current() -> Result<ProcessInstance, PublicError> {
        Self::inspect(std::process::id())?
            .ok_or_else(|| PublicError::new(ErrorCode::IoError, "cannot inspect current process"))
    }
    /// The identity of a process that is expected to be this installation's own, or `None` when it
    /// is gone.
    ///
    /// "Identity" is the pair *(pid, process start identity)*, because a pid alone is not a name: an
    /// operating system recycles them, and every caller here — the runtime owner lock, the runtime
    /// journal's recovery, the daemon probe — has to tell *the process we recorded* from *whatever
    /// now holds its number*. The start identity is the process's creation time on every platform
    /// that can name one, at that platform's own resolution (kernel start ticks on Linux, `lstart`
    /// on macOS, seconds since the epoch on Windows).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::IoError`] when the platform's own query fails for a reason that is not
    /// "the process is gone" — a malformed `/proc` entry, a `ps` that cannot be run. A *missing*
    /// process is [`Ok(None)`], never an error: it is the answer the callers act on.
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
            // Windows has no `/proc`, and the native way to ask this question — `OpenProcess` +
            // `GetProcessTimes` — is `unsafe`, which this workspace forbids outright
            // (`unsafe_code = "forbid"`). So the question goes through `sysinfo`, which does that
            // work behind a safe API and returns the same fact macOS answers with `ps -o lstart`:
            // the process's creation time, here in seconds since the epoch. One second is also the
            // resolution macOS has always had, so the three platforms differ only in the *format*
            // of `start_id` and never in what it means.
            let mut system = sysinfo::System::new();
            let wanted = sysinfo::Pid::from_u32(pid);
            system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[wanted]), true);
            let Some(process) = system.process(wanted) else {
                // No process holds this pid: it exited, or it never existed. Both are the answer
                // every caller here reads as "gone", and it is the answer that lets the owner lock
                // break a record left by an instance that was killed rather than exited — which is
                // the failure this function used to make permanent by reporting every pid as live.
                return Ok(None);
            };
            let started = process.start_time();
            if started == 0 {
                // The process is there but its creation time was not readable (a protected process
                // this user may not query). Reporting it as gone would let a caller take over a
                // live owner's lock, so the answer is "alive, identity unverifiable" — the same
                // conservative placeholder Windows had before, now reached only when it is the
                // honest one rather than for every pid on the machine.
                return Ok(Some(ProcessInstance {
                    pid,
                    start_id: format!("{UNVERIFIABLE_START_PREFIX}{pid}"),
                }));
            }
            return Ok(Some(ProcessInstance {
                pid,
                start_id: format!("start:{started}"),
            }));
        }
        #[allow(unreachable_code)]
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::{ProcessIdentity, ProcessInstance, UNVERIFIABLE_START_PREFIX};

    /// The running test process is present, and its identity is this platform's creation time —
    /// not the pid, which is the entire point of `start_id`: a pid says which number a process
    /// had, and only the start identity says whether it is still *that* process.
    #[test]
    fn the_running_process_has_a_creation_time_identity() {
        let me = ProcessIdentity::current().expect("the test process exists");
        assert_eq!(me.pid, std::process::id());
        #[cfg(windows)]
        assert!(
            me.start_id
                .strip_prefix("start:")
                .and_then(|seconds| seconds.parse::<u64>().ok())
                .is_some_and(|seconds| seconds > 0),
            "windows must stamp a real creation time, got {:?}",
            me.start_id
        );
        let again = ProcessIdentity::inspect(std::process::id())
            .expect("the query itself succeeds")
            .expect("the test process is still here");
        assert_eq!(again, me, "two reads of one process cannot disagree");
    }

    /// A pid no process can hold answers "gone" — the answer the owner lock needs to break a
    /// record left behind by an instance that was killed rather than exited.
    #[test]
    fn a_pid_no_process_can_hold_is_gone() {
        let found = ProcessIdentity::inspect(u32::MAX).expect("the query itself succeeds");
        assert!(found.is_none(), "no process may hold pid u32::MAX");
    }

    /// A creation time is verifiable; the placeholder a platform returns when it cannot read one is
    /// not. The recovery path gives those two answers different actions (`ADR-0174`).
    #[test]
    fn the_placeholder_is_not_a_verified_identity() {
        let read = ProcessInstance {
            pid: 5008,
            start_id: "start:1792748721".to_owned(),
        };
        assert!(read.identity_is_verifiable());
        let unread = ProcessInstance {
            pid: 5008,
            start_id: format!("{UNVERIFIABLE_START_PREFIX}5008"),
        };
        assert!(!unread.identity_is_verifiable());
    }
}
