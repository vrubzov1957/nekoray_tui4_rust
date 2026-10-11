use neko_domain::{
    ErrorCode, OperationId, OperationKind, OperationSnapshot, OperationState, PublicError,
    TestProgressSummary,
};
use std::collections::{HashMap, VecDeque};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

const OPERATION_QUEUE_CAPACITY: usize = 128;
const OPERATION_HISTORY_LIMIT: usize = 256;

#[derive(Debug, Clone)]
pub struct OperationRegistry {
    tx: mpsc::Sender<Msg>,
}

#[derive(Debug)]
struct Entry {
    snapshot: OperationSnapshot,
    cancellation: CancellationToken,
    busy_key: Option<String>,
}

#[derive(Debug)]
enum Msg {
    Begin {
        kind: OperationKind,
        busy_key: Option<String>,
        total: Option<u64>,
        message: Option<String>,
        reply: oneshot::Sender<Result<(OperationSnapshot, CancellationToken), PublicError>>,
    },
    Progress {
        id: OperationId,
        completed: u64,
        message: Option<String>,
        test_progress: Option<TestProgressSummary>,
        reply: oneshot::Sender<Result<OperationSnapshot, PublicError>>,
    },
    Finish {
        id: OperationId,
        message: Option<String>,
        reply: oneshot::Sender<Result<OperationSnapshot, PublicError>>,
    },
    Fail {
        id: OperationId,
        error: PublicError,
        reply: oneshot::Sender<Result<OperationSnapshot, PublicError>>,
    },
    /// Finish **successfully but with an error attached** (snapshot handbook §10.6).
    ///
    /// The shape a partial restore needs: the transaction completed, and the outcome is worth
    /// reporting as an error because something was skipped. `Fail` cannot express it — that is a
    /// failed operation — and `Finish` cannot either, because the interface decides the footer's
    /// severity from `error.is_some()` (§13.7), so an errorless `Finished` would paint a partial
    /// restore green.
    FinishWithError {
        id: OperationId,
        message: Option<String>,
        error: PublicError,
        reply: oneshot::Sender<Result<OperationSnapshot, PublicError>>,
    },
    /// Finish as **cancelled** with a message (§10.6).
    ///
    /// Distinct from `Cancel`, which is the *request* to cancel and answers the caller; this is the
    /// task reporting that it honoured one. The distinction matters for a restore, where a cancel
    /// before `T5` also puts stopped zapret exits back: the operation is `Cancelled` and the message
    /// says what was restored.
    FinishCancelled {
        id: OperationId,
        message: Option<String>,
        reply: oneshot::Sender<Result<OperationSnapshot, PublicError>>,
    },
    Cancel {
        id: OperationId,
        reply: oneshot::Sender<Result<OperationSnapshot, PublicError>>,
    },
    Get {
        id: OperationId,
        reply: oneshot::Sender<Result<OperationSnapshot, PublicError>>,
    },
    List {
        reply: oneshot::Sender<Vec<OperationSnapshot>>,
    },
}

impl OperationRegistry {
    #[must_use]
    pub fn spawn() -> Self {
        let (tx, mut rx) = mpsc::channel::<Msg>(OPERATION_QUEUE_CAPACITY);
        tokio::spawn(async move {
            let mut entries = HashMap::<OperationId, Entry>::new();
            let mut order = VecDeque::<OperationId>::new();
            while let Some(msg) = rx.recv().await {
                match msg {
                    Msg::Begin {
                        kind,
                        busy_key,
                        total,
                        message,
                        reply,
                    } => {
                        prune(&mut entries, &mut order);
                        if let Some(key) = busy_key.as_deref()
                            && let Some(existing) = entries.values().find(|entry| {
                                entry.busy_key.as_deref() == Some(key)
                                    && matches!(
                                        entry.snapshot.state,
                                        OperationState::Running | OperationState::Pending
                                    )
                            })
                        {
                            let mut error = PublicError::new(
                                ErrorCode::TestBusy,
                                "a test for this scope is already running",
                            );
                            error.operation_id = Some(existing.snapshot.id);
                            let _ = reply.send(Err(error));
                            continue;
                        }
                        if entries.len() >= OPERATION_HISTORY_LIMIT {
                            let _ = reply.send(Err(PublicError::new(
                                ErrorCode::RuntimeBusy,
                                "operation registry is full",
                            )));
                            continue;
                        }
                        let id = OperationId::new();
                        let snapshot = OperationSnapshot {
                            id,
                            kind,
                            state: OperationState::Running,
                            scope: busy_key.clone(),
                            completed: 0,
                            total,
                            message,
                            error: None,
                            test_progress: matches!(
                                kind,
                                OperationKind::LatencyTest | OperationKind::SpeedTest
                            )
                            .then_some(TestProgressSummary::default()),
                        };
                        let cancellation = CancellationToken::new();
                        entries.insert(
                            id,
                            Entry {
                                snapshot: snapshot.clone(),
                                cancellation: cancellation.clone(),
                                busy_key,
                            },
                        );
                        order.push_back(id);
                        let _ = reply.send(Ok((snapshot, cancellation)));
                    }
                    Msg::Progress {
                        id,
                        completed,
                        message,
                        test_progress,
                        reply,
                    } => {
                        let result = entries
                            .get_mut(&id)
                            .ok_or_else(|| {
                                PublicError::new(ErrorCode::NotFound, "operation not found")
                            })
                            .map(|entry| {
                                if matches!(
                                    entry.snapshot.state,
                                    OperationState::Running | OperationState::Pending
                                ) {
                                    entry.snapshot.completed = entry
                                        .snapshot
                                        .total
                                        .map_or(completed, |total| completed.min(total));
                                    if message.is_some() {
                                        entry.snapshot.message = message;
                                    }
                                    if let Some(summary) = test_progress {
                                        entry.snapshot.test_progress = Some(summary);
                                    }
                                }
                                entry.snapshot.clone()
                            });
                        let _ = reply.send(result);
                    }
                    Msg::Finish { id, message, reply } => {
                        let result = entries
                            .get_mut(&id)
                            .ok_or_else(|| {
                                PublicError::new(ErrorCode::NotFound, "operation not found")
                            })
                            .map(|entry| {
                                if entry.snapshot.state != OperationState::Cancelled {
                                    entry.snapshot.state = OperationState::Finished;
                                    if let Some(total) = entry.snapshot.total {
                                        entry.snapshot.completed = total;
                                    }
                                    if message.is_some() {
                                        entry.snapshot.message = message;
                                    }
                                    entry.snapshot.error = None;
                                }
                                entry.snapshot.clone()
                            });
                        let _ = reply.send(result);
                    }
                    Msg::Fail {
                        id,
                        mut error,
                        reply,
                    } => {
                        let result = entries
                            .get_mut(&id)
                            .ok_or_else(|| {
                                PublicError::new(ErrorCode::NotFound, "operation not found")
                            })
                            .map(|entry| {
                                if entry.snapshot.state != OperationState::Cancelled {
                                    error.operation_id = Some(id);
                                    entry.snapshot.state = OperationState::Failed;
                                    entry.snapshot.message = Some(error.message.clone());
                                    entry.snapshot.error = Some(error);
                                }
                                entry.snapshot.clone()
                            });
                        let _ = reply.send(result);
                    }
                    Msg::FinishWithError {
                        id,
                        message,
                        mut error,
                        reply,
                    } => {
                        let result = entries
                            .get_mut(&id)
                            .ok_or_else(|| {
                                PublicError::new(ErrorCode::NotFound, "operation not found")
                            })
                            .map(|entry| {
                                if entry.snapshot.state != OperationState::Cancelled {
                                    error.operation_id = Some(id);
                                    entry.snapshot.state = OperationState::Finished;
                                    if let Some(total) = entry.snapshot.total {
                                        entry.snapshot.completed = total;
                                    }
                                    entry.snapshot.message = message;
                                    entry.snapshot.error = Some(error);
                                }
                                entry.snapshot.clone()
                            });
                        let _ = reply.send(result);
                    }
                    Msg::FinishCancelled { id, message, reply } => {
                        let result = entries
                            .get_mut(&id)
                            .ok_or_else(|| {
                                PublicError::new(ErrorCode::NotFound, "operation not found")
                            })
                            .map(|entry| {
                                if matches!(
                                    entry.snapshot.state,
                                    OperationState::Running | OperationState::Pending
                                ) {
                                    entry.snapshot.state = OperationState::Cancelled;
                                    entry.snapshot.message = message;
                                }
                                entry.snapshot.clone()
                            });
                        let _ = reply.send(result);
                    }
                    Msg::Cancel { id, reply } => {
                        let result = entries
                            .get_mut(&id)
                            .ok_or_else(|| {
                                PublicError::new(ErrorCode::NotFound, "operation not found")
                            })
                            .map(|entry| {
                                if matches!(
                                    entry.snapshot.state,
                                    OperationState::Running | OperationState::Pending
                                ) {
                                    entry.cancellation.cancel();
                                    entry.snapshot.state = OperationState::Cancelled;
                                    entry.snapshot.message = Some("cancelled".into());
                                }
                                entry.snapshot.clone()
                            });
                        let _ = reply.send(result);
                    }
                    Msg::Get { id, reply } => {
                        let result = entries
                            .get(&id)
                            .map(|entry| entry.snapshot.clone())
                            .ok_or_else(|| {
                                PublicError::new(ErrorCode::NotFound, "operation not found")
                            });
                        let _ = reply.send(result);
                    }
                    Msg::List { reply } => {
                        let list = order
                            .iter()
                            .filter_map(|id| entries.get(id).map(|entry| entry.snapshot.clone()))
                            .collect();
                        let _ = reply.send(list);
                    }
                }
            }
        });
        Self { tx }
    }

    pub async fn begin(
        &self,
        kind: OperationKind,
        total: Option<u64>,
        message: Option<String>,
    ) -> Result<(OperationSnapshot, CancellationToken), PublicError> {
        self.begin_inner(kind, None, total, message).await
    }

    /// Begin a test-shaped operation, which is one that has a scope to be busy on.
    ///
    /// The scope is what makes "start" and "cancel" the same key: a second `LatencyTest` for the
    /// group already being tested is refused with [`ErrorCode::TestBusy`] and the id of the running
    /// one, which is exactly what a caller needs in order to toggle instead of duplicate.
    ///
    /// `ZapretTest` belongs here for the same reason and not merely to satisfy the assertion: a sweep
    /// restarts the raw-tier engine once per strategy, so two of them interleaved would each be
    /// measuring a datapath the other keeps changing.
    pub async fn begin_test(
        &self,
        kind: OperationKind,
        scope_key: impl Into<String>,
        total: Option<u64>,
        message: Option<String>,
    ) -> Result<(OperationSnapshot, CancellationToken), PublicError> {
        debug_assert!(matches!(
            kind,
            OperationKind::LatencyTest | OperationKind::SpeedTest | OperationKind::ZapretTest
        ));
        self.begin_inner(kind, Some(scope_key.into()), total, message)
            .await
    }

    async fn begin_inner(
        &self,
        kind: OperationKind,
        busy_key: Option<String>,
        total: Option<u64>,
        message: Option<String>,
    ) -> Result<(OperationSnapshot, CancellationToken), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Msg::Begin {
                kind,
                busy_key,
                total,
                message,
                reply: tx,
            })
            .await
            .map_err(closed)?;
        rx.await.map_err(closed)?
    }

    pub async fn progress(
        &self,
        id: OperationId,
        completed: u64,
        message: Option<String>,
    ) -> Result<OperationSnapshot, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Msg::Progress {
                id,
                completed,
                message,
                test_progress: None,
                reply: tx,
            })
            .await
            .map_err(closed)?;
        rx.await.map_err(closed)?
    }

    pub async fn test_progress(
        &self,
        id: OperationId,
        completed: u64,
        summary: TestProgressSummary,
    ) -> Result<OperationSnapshot, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Msg::Progress {
                id,
                completed,
                message: None,
                test_progress: Some(summary),
                reply: tx,
            })
            .await
            .map_err(closed)?;
        rx.await.map_err(closed)?
    }

    pub async fn finish(
        &self,
        id: OperationId,
        message: Option<String>,
    ) -> Result<OperationSnapshot, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Msg::Finish {
                id,
                message,
                reply: tx,
            })
            .await
            .map_err(closed)?;
        rx.await.map_err(closed)?
    }

    pub async fn fail(
        &self,
        id: OperationId,
        error: PublicError,
    ) -> Result<OperationSnapshot, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Msg::Fail {
                id,
                error,
                reply: tx,
            })
            .await
            .map_err(closed)?;
        rx.await.map_err(closed)?
    }

    /// Finish **successfully with an error attached** (snapshot handbook §10.6).
    ///
    /// The partial-restore outcome: the operation is `Finished`, and `error` is what tells the footer
    /// to paint it red (§13.7). `fail` is not a substitute — that would claim the operation did not
    /// complete.
    pub async fn finish_with_error(
        &self,
        id: OperationId,
        message: Option<String>,
        error: PublicError,
    ) -> Result<OperationSnapshot, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Msg::FinishWithError {
                id,
                message,
                error,
                reply: tx,
            })
            .await
            .map_err(closed)?;
        rx.await.map_err(closed)?
    }

    /// Report that the task honoured a cancellation (§10.6).
    pub async fn finish_cancelled(
        &self,
        id: OperationId,
        message: Option<String>,
    ) -> Result<OperationSnapshot, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Msg::FinishCancelled {
                id,
                message,
                reply: tx,
            })
            .await
            .map_err(closed)?;
        rx.await.map_err(closed)?
    }

    pub async fn cancel(&self, id: OperationId) -> Result<OperationSnapshot, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Msg::Cancel { id, reply: tx })
            .await
            .map_err(closed)?;
        rx.await.map_err(closed)?
    }

    pub async fn get(&self, id: OperationId) -> Result<OperationSnapshot, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Msg::Get { id, reply: tx })
            .await
            .map_err(closed)?;
        rx.await.map_err(closed)?
    }

    pub async fn list(&self) -> Vec<OperationSnapshot> {
        let (tx, rx) = oneshot::channel();
        if self.tx.send(Msg::List { reply: tx }).await.is_err() {
            return Vec::new();
        }
        rx.await.unwrap_or_default()
    }
}

fn prune(entries: &mut HashMap<OperationId, Entry>, order: &mut VecDeque<OperationId>) {
    while entries.len() >= OPERATION_HISTORY_LIMIT {
        // Running operations are never evicted merely because an older long-running task happens
        // to be at the front. Remove the oldest terminal operation anywhere in the bounded ring.
        let Some(position) = order.iter().position(|id| {
            entries.get(id).is_some_and(|entry| {
                matches!(
                    entry.snapshot.state,
                    OperationState::Finished | OperationState::Failed | OperationState::Cancelled
                )
            })
        }) else {
            break;
        };
        if let Some(id) = order.remove(position) {
            entries.remove(&id);
        }
    }
}

fn closed<T: std::fmt::Display>(error: T) -> PublicError {
    PublicError::new(ErrorCode::Internal, "operation registry unavailable")
        .detail(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn same_test_scope_is_busy_until_terminal() {
        let registry = OperationRegistry::spawn();
        let (first, _) = registry
            .begin_test(
                OperationKind::LatencyTest,
                "group:one",
                Some(1),
                Some("latency".into()),
            )
            .await
            .expect("first operation");
        let error = registry
            .begin_test(OperationKind::SpeedTest, "group:one", Some(1), None)
            .await
            .expect_err("same scope must be busy across test kinds");
        assert_eq!(error.code, ErrorCode::TestBusy);
        assert_eq!(error.operation_id, Some(first.id));
        assert_eq!(first.scope.as_deref(), Some("group:one"));
        registry.finish(first.id, None).await.expect("finish");
        registry
            .begin_test(OperationKind::SpeedTest, "group:one", Some(1), None)
            .await
            .expect("scope released after finish");
    }

    #[tokio::test]
    async fn different_test_scopes_can_run_concurrently() {
        let registry = OperationRegistry::spawn();
        registry
            .begin_test(OperationKind::LatencyTest, "group:one", Some(1), None)
            .await
            .expect("first scope");
        registry
            .begin_test(OperationKind::LatencyTest, "group:two", Some(1), None)
            .await
            .expect("second scope");
    }

    #[tokio::test]
    async fn structured_test_progress_survives_finish() {
        let registry = OperationRegistry::spawn();
        let (operation, _) = registry
            .begin_test(OperationKind::LatencyTest, "all-groups", Some(7), None)
            .await
            .expect("test operation");
        assert_eq!(
            operation.test_progress,
            Some(TestProgressSummary::default())
        );

        let summary = TestProgressSummary {
            reachable: 2,
            available: 3,
            unavailable: 1,
            errors: 0,
        };
        let progress = registry
            .test_progress(operation.id, 6, summary)
            .await
            .expect("progress");
        assert_eq!(progress.completed, 6);
        assert_eq!(progress.test_progress, Some(summary));

        let finished = registry
            .finish(operation.id, Some("done".into()))
            .await
            .expect("finish");
        assert_eq!(finished.completed, 7);
        assert_eq!(finished.test_progress, Some(summary));
    }
}
