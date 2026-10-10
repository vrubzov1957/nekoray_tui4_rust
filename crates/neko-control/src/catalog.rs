use neko_domain::{CatalogSnapshot, GroupId, ServerId, ServerPatch, ServerSummary};
use std::collections::HashMap;
use tokio::sync::{mpsc, oneshot};

const QUEUE: usize = 256;

/// Single-owner active-catalog actor. The hot patch path mutates one row in place through `by_id`
/// and therefore stays O(1) with respect to group size. Full `Vec<ServerSummary>` cloning happens
/// only for an explicit snapshot request (startup/group switch/resync), never for telemetry patches.
#[derive(Debug, Clone)]
pub struct CatalogHandle {
    tx: mpsc::Sender<Cmd>,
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
    Meta {
        reply: oneshot::Sender<Option<(GroupId, u64, usize)>>,
    },
}

impl CatalogHandle {
    #[must_use]
    pub fn spawn() -> Self {
        let (tx, mut rx) = mpsc::channel(QUEUE);
        tokio::spawn(async move {
            let mut active: Option<ActiveCatalog> = None;
            while let Some(cmd) = rx.recv().await {
                match cmd {
                    Cmd::Install {
                        group_id,
                        revision,
                        rows,
                    } => {
                        let by_id = rows
                            .iter()
                            .enumerate()
                            .map(|(index, row)| (row.id, index))
                            .collect();
                        active = Some(ActiveCatalog {
                            group_id,
                            revision,
                            rows,
                            by_id,
                        });
                    }
                    Cmd::Patch {
                        server_id,
                        update_rev,
                        patch,
                    } => {
                        let Some(catalog) = active.as_mut() else {
                            continue;
                        };
                        let Some(&index) = catalog.by_id.get(&server_id) else {
                            continue;
                        };
                        let Some(row) = catalog.rows.get_mut(index) else {
                            continue;
                        };
                        if update_rev < row.update_rev {
                            continue;
                        }
                        apply_patch(row, update_rev, patch);
                    }
                    Cmd::Snapshot { reply } => {
                        let snapshot = active.as_ref().map(|catalog| CatalogSnapshot {
                            group_id: catalog.group_id,
                            revision: catalog.revision,
                            total: catalog.rows.len(),
                            rows: catalog.rows.clone(),
                        });
                        let _ = reply.send(snapshot);
                    }
                    Cmd::Meta { reply } => {
                        let meta = active.as_ref().map(|catalog| {
                            (catalog.group_id, catalog.revision, catalog.rows.len())
                        });
                        let _ = reply.send(meta);
                    }
                }
            }
        });
        Self { tx }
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

    pub async fn meta(&self) -> Option<(GroupId, u64, usize)> {
        let (tx, rx) = oneshot::channel();
        if self.tx.send(Cmd::Meta { reply: tx }).await.is_err() {
            return None;
        }
        rx.await.ok().flatten()
    }

    pub async fn snapshot(&self) -> Option<CatalogSnapshot> {
        let (tx, rx) = oneshot::channel();
        if self.tx.send(Cmd::Snapshot { reply: tx }).await.is_err() {
            return None;
        }
        rx.await.ok().flatten()
    }
}

fn apply_patch(row: &mut ServerSummary, update_rev: u64, patch: ServerPatch) {
    if let Some(value) = patch.test_status {
        row.test_status = value;
    }
    if let Some(value) = patch.latency_ms {
        row.latency_ms = value;
    }
    if let Some(value) = patch.speed_down_mbps {
        row.speed_down_mbps = value;
    }
    if let Some(value) = patch.speed_up_mbps {
        row.speed_up_mbps = value;
    }
    if let Some(value) = patch.geo_country_code {
        row.geo_country_code = value.map(Into::into);
    }
    if let Some(value) = patch.geo_city {
        row.geo_city = value.map(Into::into);
    }
    // `CD-14`: the chain mark rides the same patch as the number it qualifies, and **absent means
    // leave it alone** — the same tri-state the store's `patch_latency`/`patch_speed` use. A `Running`
    // row, a cancelled probe restoring the previous verdict and a compatibility pre-check that never
    // ran a probe all write a status with no mark, and overwriting with `false` would silently
    // un-chain a row the user is looking at.
    if let Some(value) = patch.measured_via_chain {
        row.measured_via_chain = value;
    }
    if let Some(value) = patch.traffic_up_total {
        row.traffic_up_total = value;
    }
    if let Some(value) = patch.traffic_down_total {
        row.traffic_down_total = value;
    }
    row.update_rev = update_rev;
}

#[cfg(test)]
mod tests {
    use super::*;
    use neko_domain::{ProtocolKind, TestStatus};
    use std::sync::Arc;

    fn row(id: ServerId, group_id: GroupId, update_rev: u64) -> ServerSummary {
        ServerSummary {
            id,
            group_id,
            protocol: ProtocolKind::Socks,
            required_backend: neko_domain::RequiredBackend::SingBox,
            address: Arc::from("127.0.0.1"),
            port: 1080,
            name: Arc::from("node"),
            geo_country_code: None,
            geo_city: None,
            test_status: TestStatus::Unknown,
            latency_ms: None,
            speed_down_mbps: None,
            speed_up_mbps: None,
            traffic_up_total: 0,
            traffic_down_total: 0,
            sort_order: 0,
            search_key: Arc::from("node 127.0.0.1"),
            update_rev,
            measured_via_chain: false,
        }
    }

    /// `CD-14`: the chain mark rides the same patch as the number it qualifies, and the interface has
    /// to show it — a row whose last measurement ran through a chain but whose cell says nothing is the
    /// user's "it feels like the tests are not going through the primary", and it was a real defect: the
    /// store kept the flag and this patch dropped it.
    ///
    /// The tri-state is the other half: `None` means "not a measurement", and a patch that carried no
    /// mark must not clear one a real measurement left.
    #[test]
    fn the_chain_mark_rides_the_patch_and_none_leaves_it_alone() {
        let mut row = row(ServerId::new(), GroupId::new(), 5);
        assert!(!row.measured_via_chain);

        apply_patch(
            &mut row,
            6,
            ServerPatch {
                test_status: Some(TestStatus::Available),
                measured_via_chain: Some(true),
                ..ServerPatch::default()
            },
        );
        assert!(row.measured_via_chain, "a chained measurement is marked");
        assert_eq!(row.test_status, TestStatus::Available);

        // A status write with no mark — the `Running` case — must not clear it.
        apply_patch(
            &mut row,
            7,
            ServerPatch {
                test_status: Some(TestStatus::Running),
                ..ServerPatch::default()
            },
        );
        assert!(
            row.measured_via_chain,
            "an unmarked patch leaves the mark alone"
        );

        // And an explicit `false` is the only thing that clears it: the cancelled-probe restore.
        apply_patch(
            &mut row,
            8,
            ServerPatch {
                measured_via_chain: Some(false),
                ..ServerPatch::default()
            },
        );
        assert!(!row.measured_via_chain);
    }

    #[tokio::test]
    async fn stale_patch_is_ignored_and_current_patch_is_in_place() {
        let group_id = GroupId::new();
        let server_id = ServerId::new();
        let handle = CatalogHandle::spawn();
        handle
            .install(group_id, 7, vec![row(server_id, group_id, 5)])
            .await;
        handle
            .patch(
                server_id,
                4,
                ServerPatch {
                    latency_ms: Some(Some(999)),
                    ..ServerPatch::default()
                },
            )
            .await;
        handle
            .patch(
                server_id,
                6,
                ServerPatch {
                    latency_ms: Some(Some(42)),
                    ..ServerPatch::default()
                },
            )
            .await;
        let snapshot = handle.snapshot().await.expect("catalog");
        assert_eq!(snapshot.rows[0].latency_ms, Some(42));
        assert_eq!(snapshot.rows[0].update_rev, 6);
    }
}
