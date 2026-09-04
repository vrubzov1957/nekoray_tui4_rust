use neko_domain::{
    ErrorCode, OperationId, OperationKind, OperationSnapshot, OperationState, PublicError,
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
}

#[derive(Debug)]
enum Msg {
    Begin {
        kind: OperationKind,
        total: Option<u64>,
        message: Option<String>,
        reply: oneshot::Sender<Result<(OperationSnapshot, CancellationToken), PublicError>>,
    },
    Progress {
        id: OperationId,
        completed: u64,
        message: Option<String>,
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
                        total,
                        message,
                        reply,
                    } => {
                        prune(&mut entries, &mut order);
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
                            completed: 0,
                            total,
                            message,
                            error: None,
                        };
                        let cancellation = CancellationToken::new();
                        entries.insert(
                            id,
                            Entry {
                                snapshot: snapshot.clone(),
                                cancellation: cancellation.clone(),
                            },
                        );
                        order.push_back(id);
                        let _ = reply.send(Ok((snapshot, cancellation)));
                    }
                    Msg::Progress {
                        id,
                        completed,
                        message,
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
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Msg::Begin {
                kind,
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
