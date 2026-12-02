//! The process-wide budget for server measurements.
//!
//! A sweep is not the only thing that measures. The interface can run a latency sweep over one group
//! while another one runs over a second group and a speed sweep over a third; each of those used to
//! take its own `buffer_unordered(32)` and start its own sidecar and test proxy per row. Three scopes
//! therefore meant up to 96 concurrent probes and ~190 child processes, which is how a machine with a
//! 256-descriptor soft limit answered `Too many open files` on the next `xray` spawn (iteration 106).
//!
//! The limit belongs to the **machine**, not to a group, so it is one scheduler per process:
//!
//! * [`acquire`](TestScheduler::acquire) is the hard cap on probes that may be measuring at once;
//! * [`enter`](TestScheduler::enter)/[`leave`](TestScheduler::leave) count how many live sweeps own a
//!   node, so a release can stop that node's sidecar only when the last owner is done — and never a
//!   node another sweep is still measuring;
//! * [`active_ids`](TestScheduler::active_ids) is the union every sweep-end retain must keep.
//!
//! A permit is held for the whole probe, including the sidecar start and the test proxy, so the cap is
//! on processes as well as on requests. The count is per node rather than a set because latency and
//! speed can legitimately measure the same row at the same time.

use neko_domain::ServerId;
use std::{collections::HashMap, sync::Arc};
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore};

/// How many probes may measure at once across every sweep in this process.
///
/// Chosen against the descriptor budget rather than against the fastest possible sweep: one probe
/// holds a sidecar (a child and its stderr pipe) and a test proxy (a child and two pipes), plus the
/// sockets of the probe itself — roughly five descriptors. Sixteen probes stay near a hundred
/// descriptors beside the plan and the database, comfortably under the 256 a launchd-style process
/// receives. It is also low enough that a 3-group sweep no longer opens 96 tunnels at once.
pub(crate) const DEFAULT_CONCURRENCY: usize = 16;

#[derive(Debug, Clone)]
pub(crate) struct TestScheduler {
    permits: Arc<Semaphore>,
    /// How many live probes are measuring each node. Empty is the ordinary state.
    active: Arc<Mutex<HashMap<ServerId, usize>>>,
}

impl Default for TestScheduler {
    fn default() -> Self {
        Self::new(DEFAULT_CONCURRENCY)
    }
}

impl TestScheduler {
    #[must_use]
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            permits: Arc::new(Semaphore::new(limit.max(1))),
            active: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Wait for one probe slot. The permit is released when it is dropped.
    pub(crate) async fn acquire(&self) -> OwnedSemaphorePermit {
        // `acquire_owned` cannot fail: the semaphore is never closed (`close` is not called anywhere).
        Arc::clone(&self.permits)
            .acquire_owned()
            .await
            .expect("the test semaphore is never closed")
    }

    /// Record that a probe is now measuring `id`.
    pub(crate) async fn enter(&self, id: ServerId) {
        *self.active.lock().await.entry(id).or_insert(0) += 1;
    }

    /// Record that a probe finished `id`; answers whether that was the **last** owner.
    pub(crate) async fn leave(&self, id: ServerId) -> bool {
        let mut active = self.active.lock().await;
        match active.get_mut(&id) {
            Some(count) if *count > 1 => {
                *count -= 1;
                false
            }
            Some(_) => {
                active.remove(&id);
                true
            }
            // A probe that never entered (a cancelled future, or a double release) must not turn into
            // a phantom owner that keeps a sidecar alive for the life of the process.
            None => true,
        }
    }

    /// Whether a live probe is measuring `id` right now.
    #[cfg(test)]
    pub(crate) async fn is_active(&self, id: ServerId) -> bool {
        self.active.lock().await.contains_key(&id)
    }

    /// The union of every node a live probe is measuring, in the spelling the sidecar registry uses.
    pub(crate) async fn active_ids(&self) -> Vec<String> {
        self.active
            .lock()
            .await
            .keys()
            .map(ServerId::to_string)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// The cap is **global**: a second consumer cannot get a slot while the first holds them all.
    ///
    /// This is the regression the iteration exists for. Before it, every sweep called
    /// `buffer_unordered(32)` for itself, so the number of concurrent engines was a product of how
    /// many groups the user had started rather than a property of the machine.
    #[tokio::test]
    async fn the_ceiling_is_shared_by_every_consumer() {
        let scheduler = TestScheduler::new(2);
        let first = scheduler.acquire().await;
        let second = scheduler.acquire().await;

        let waiting = {
            let scheduler = scheduler.clone();
            tokio::spawn(async move {
                let _permit = scheduler.acquire().await;
                7u8
            })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            !waiting.is_finished(),
            "a third probe must wait while two slots are held"
        );

        drop(first);
        let answer = tokio::time::timeout(Duration::from_secs(2), waiting)
            .await
            .expect("the freed slot admits the waiter")
            .expect("the waiter does not panic");
        assert_eq!(answer, 7);
        drop(second);
    }

    /// Two sweeps measuring the same node keep it until both are done.
    ///
    /// A set rather than a counter would release the node when either sweep ended, and the other
    /// sweep's proxy would then be dialling a killed listener.
    #[tokio::test]
    async fn a_node_is_released_only_by_its_last_owner() {
        let scheduler = TestScheduler::new(4);
        let id = ServerId::new();
        scheduler.enter(id).await;
        scheduler.enter(id).await;
        assert!(scheduler.is_active(id).await);
        assert!(!scheduler.leave(id).await, "one owner remains");
        assert!(scheduler.is_active(id).await);
        assert!(scheduler.leave(id).await, "the last owner releases");
        assert!(!scheduler.is_active(id).await);
        assert!(
            scheduler.leave(id).await,
            "a release without an owner is still a release, not a phantom"
        );
    }
}
