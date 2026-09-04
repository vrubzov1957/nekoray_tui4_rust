use neko_domain::{CatalogSnapshot, GroupId, PublicError, ServerId, ServerPatch, ServerSummary};
use std::{collections::HashMap, sync::Arc};
use tokio::sync::{mpsc, oneshot, watch};

const QUEUE: usize = 256;
#[derive(Debug, Clone)]
pub struct CatalogHandle {
    tx: mpsc::Sender<Cmd>,
    rx: watch::Receiver<Option<Arc<ActiveCatalog>>>,
}
#[derive(Debug)]
struct ActiveCatalog {
    group_id: GroupId,
    revision: u64,
    rows: Vec<ServerSummary>,
    by_id: HashMap<ServerId, usize>,
}
#[derive(Debug)]
enum Cmd {
    Install {
        group_id: GroupId,
        revision: u64,
        rows: Vec<ServerSummary>,
    },
    Patch {
        server_id: ServerId,
        update_rev: u64,
        patch: ServerPatch,
    },
    Snapshot {
        reply: oneshot::Sender<Option<CatalogSnapshot>>,
    },
}
impl CatalogHandle {
    pub fn spawn() -> Self {
        let (tx, mut rx) = mpsc::channel(QUEUE);
        let (wtx, wrx) = watch::channel(None);
        tokio::spawn(async move {
            let mut active: Option<Arc<ActiveCatalog>> = None;
            while let Some(cmd) = rx.recv().await {
                match cmd {
                    Cmd::Install {
                        group_id,
                        revision,
                        rows,
                    } => {
                        let by_id = rows.iter().enumerate().map(|(i, r)| (r.id, i)).collect();
                        active = Some(Arc::new(ActiveCatalog {
                            group_id,
                            revision,
                            rows,
                            by_id,
                        }));
                        let _ = wtx.send(active.clone());
                    }
                    Cmd::Patch {
                        server_id,
                        update_rev,
                        patch,
                    } => {
                        if let Some(old) = active.as_ref() {
                            if let Some(&idx) = old.by_id.get(&server_id) {
                                let mut next = ActiveCatalog {
                                    group_id: old.group_id,
                                    revision: old.revision,
                                    rows: old.rows.clone(),
                                    by_id: old.by_id.clone(),
                                };
                                let row = &mut next.rows[idx];
                                if update_rev >= row.update_rev {
                                    if let Some(v) = patch.test_status {
                                        row.test_status = v;
                                    }
                                    if let Some(v) = patch.latency_ms {
                                        row.latency_ms = v;
                                    }
                                    if let Some(v) = patch.speed_down_mbps {
                                        row.speed_down_mbps = v;
                                    }
                                    if let Some(v) = patch.speed_up_mbps {
                                        row.speed_up_mbps = v;
                                    }
                                    if let Some(v) = patch.traffic_up_total {
                                        row.traffic_up_total = v;
                                    }
                                    if let Some(v) = patch.traffic_down_total {
                                        row.traffic_down_total = v;
                                    }
                                    row.update_rev = update_rev;
                                }
                                active = Some(Arc::new(next));
                                let _ = wtx.send(active.clone());
                            }
                        }
                    }
                    Cmd::Snapshot { reply } => {
                        let value = active.as_ref().map(|a| CatalogSnapshot {
                            group_id: a.group_id,
                            revision: a.revision,
                            total: a.rows.len(),
                            rows: a.rows.clone(),
                        });
                        let _ = reply.send(value);
                    }
                }
            }
        });
        Self { tx, rx: wrx }
    }
    pub async fn install(&self, group_id: GroupId, revision: u64, rows: Vec<ServerSummary>) {
        let _ = self
            .tx
            .send(Cmd::Install {
                group_id,
                revision,
                rows,
            })
            .await;
    }
    pub async fn patch(&self, server_id: ServerId, update_rev: u64, patch: ServerPatch) {
        let _ = self
            .tx
            .send(Cmd::Patch {
                server_id,
                update_rev,
                patch,
            })
            .await;
    }
    pub async fn snapshot(&self) -> Option<CatalogSnapshot> {
        let (tx, rx) = oneshot::channel();
        if self.tx.send(Cmd::Snapshot { reply: tx }).await.is_err() {
            return None;
        }
        rx.await.ok().flatten()
    }
    pub fn subscribe(&self) -> watch::Receiver<Option<Arc<CatalogSnapshotView>>> {
        let mut source = self.rx.clone();
        let (initial_tx, initial_rx) = watch::channel(None);
        tokio::spawn(async move {
            loop {
                if source.changed().await.is_err() {
                    break;
                }
                let view = source.borrow().as_ref().map(|a| {
                    Arc::new(CatalogSnapshotView {
                        group_id: a.group_id,
                        revision: a.revision,
                        len: a.rows.len(),
                    })
                });
                let _ = initial_tx.send(view);
            }
        });
        initial_rx
    }
}
#[derive(Debug, Clone)]
pub struct CatalogSnapshotView {
    pub group_id: GroupId,
    pub revision: u64,
    pub len: usize,
}
