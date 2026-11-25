use crate::app::carried_tun_target;
use neko_domain::{
    DesiredRuntime, GroupId, PublicError, RuntimeConnection, RuntimeSnapshot, ServerId,
};

// `impl AppService` methods moved out of `app.rs` in iteration 100 (analysis stage 2a).
// The block is unchanged; only its location moved, so the facade stays one type.
impl crate::app::AppService {
    /// `disconnect_primary`: drop the Primary role and keep everything else (handbook §7.3 OFF п.1,
    /// ADR-0064).
    ///
    /// Exists because the handbook's `OFF` needs the alternative to "restore the previous Primary" to
    /// be *drop the role*, and the product had no such method: `stop_runtime` tears the whole plan
    /// down, AUX listeners included, which is a coarser operation than "stop pointing the user at
    /// this one server".
    ///
    /// It used to be written as [`Self::toggle_aux`] called on the Primary's own id, because that
    /// method's removal branch was role-blind and therefore did the right thing by accident. It no
    /// longer is: `toggle_aux` now reads the **non-primary** entry, so handing it the Primary's id is
    /// an *add* — and an add of a server that holds the Primary role is `M-9`'s refusal. Dropping the
    /// role is its own operation with its own body.
    ///
    /// Auxiliary listeners pointed at other servers survive, which is what the handbook's `OFF` wants:
    /// this is about the Primary, not about the user's other channels. The chain **intent** survives
    /// too (`CD-16`), because the session's port and password are fixed and a disconnect is not a
    /// decision to leave chain mode — which is exactly what `M-8` tells the user.
    ///
    /// # The Primary may be the only connection
    ///
    /// A plan whose only member is the Primary cannot become an empty plan: `DesiredRuntime::normalize`
    /// refuses `socks_enabled` with no connections. So the runtime is **stopped** rather than handed a
    /// plan the coordinator must reject, which is also what the user means by disconnecting the last
    /// thing they had connected.
    ///
    /// # Errors
    ///
    /// Whatever [`Self::apply_runtime`] returns, and [`Self::stop_runtime`]'s when the Primary was the
    /// only connection. A machine that has no Primary is not a failure: it answers with the current
    /// snapshot.
    pub async fn disconnect_primary(&self) -> Result<RuntimeSnapshot, PublicError> {
        self.ensure_runtime_free()?;
        // `D-05`: dropping the Primary is a read-modify-write of the connection list.
        let _move = self.inner.move_gate.lock().await;
        let current = self.inner.runtime.snapshot();
        let Some(primary) = current
            .desired
            .as_ref()
            .and_then(|desired| desired.primary())
            .map(|connection| connection.server_id)
        else {
            return Ok(current);
        };
        let profile = self.plan_profile().await?;
        let conns: Vec<RuntimeConnection> = current
            .desired
            .as_ref()
            .map(|desired| desired.connections.as_slice())
            .unwrap_or_default()
            .iter()
            .filter(|connection| !(connection.primary && connection.server_id == primary))
            .cloned()
            .collect();
        if conns.is_empty() {
            return self.stop_runtime().await;
        }
        let desired = DesiredRuntime {
            generation: current.applied.generation.saturating_add(1),
            profile_id: profile.id,
            socks_enabled: true,
            tun_enabled: current.desired.as_ref().is_some_and(|d| d.tun_enabled),
            // Dropping the Primary leaves its own exit behind: an AUX TUN is untouched by this key,
            // and a Primary TUN has nothing to bridge through once the role is gone, which is what
            // `normalize` reads as "the plane came down with its channel".
            tun_aux_port: carried_tun_target(&current),
            connections: conns,
            chain: current
                .desired
                .as_ref()
                .and_then(|desired| desired.chain.clone()),
        };
        self.apply_runtime(desired, profile).await
    }

    /// The plan left after a group's nodes are removed: the survivors and whether the Primary went.
    ///
    /// Pure so the dependency walk can be asserted without a runtime: a third-level child names its
    /// parent by **port**, and the port of a removed parent is the only link the plan carries. The walk
    /// repeats because a child can itself be a parent one level further down.
    pub(crate) fn reduce_group_connections(
        connections: &[RuntimeConnection],
        group_nodes: &std::collections::HashSet<ServerId>,
    ) -> (Vec<RuntimeConnection>, bool) {
        let mut removed_ports = std::collections::HashSet::new();
        let mut kept = Vec::with_capacity(connections.len());
        let mut primary_removed = false;
        for connection in connections {
            if group_nodes.contains(&connection.server_id) {
                primary_removed |= connection.primary;
                if let Some(port) = connection.socks_port {
                    removed_ports.insert(port);
                }
            } else {
                kept.push(connection.clone());
            }
        }
        loop {
            let mut changed = false;
            let mut survivors = Vec::with_capacity(kept.len());
            for connection in kept {
                let orphan = connection
                    .parent_port
                    .is_some_and(|port| removed_ports.contains(&port));
                if orphan {
                    if let Some(port) = connection.socks_port {
                        removed_ports.insert(port);
                    }
                    changed = true;
                } else {
                    survivors.push(connection);
                }
            }
            kept = survivors;
            if !changed {
                break;
            }
        }
        (kept, primary_removed)
    }

    /// Close one group: disconnect every node in it and every plan entry that depends on one.
    ///
    /// `w`/`z` asked to "close" a live group must mean that, not only "hide the row". The two are
    /// different operations and the interface asks which one; this is the first (`ADR-0252`).
    ///
    /// # What depends on a group's node
    ///
    /// * A **Primary** carries the whole plan. Removing it stops the runtime rather than leaving
    ///   channels dialling a role that no longer exists.
    /// * A third-level child names its parent by **port** (`parent_port`), and a port is not a
    ///   server id: the dependency is resolved here, where the plan is, by removing a child whose
    ///   `parent_port` belonged to a removed AUX. The walk repeats, because a child can itself carry
    ///   one more level.
    /// * An AUX TUN whose channel was removed loses its target; the plane is taken down with it
    ///   rather than pointed at a dead port.
    ///
    /// # Errors
    ///
    /// Whatever the store or [`Self::apply_runtime`] reports.
    pub async fn close_group(&self, group_id: GroupId) -> Result<RuntimeSnapshot, PublicError> {
        self.ensure_runtime_free()?;
        let _move = self.inner.move_gate.lock().await;
        let profile = self.plan_profile().await?;
        let current = self.inner.runtime.snapshot();
        let (_, rows) = self.inner.db.list_summaries(group_id).await?;
        let mut group_nodes = rows
            .into_iter()
            .map(|row| row.id)
            .collect::<std::collections::HashSet<_>>();
        let Some(desired) = current.desired.clone() else {
            return Ok(current);
        };
        // The plan records the group at connect time, so it can also name the group for a row the
        // store has since moved or removed. Both answers are "a node of this group" for the purpose
        // of closing it.
        group_nodes.extend(
            desired
                .connections
                .iter()
                .filter(|connection| connection.group_id == group_id)
                .map(|connection| connection.server_id),
        );
        if group_nodes.is_empty() {
            return Ok(current);
        }
        let (connections, primary_removed) =
            Self::reduce_group_connections(&desired.connections, &group_nodes);
        if primary_removed || connections.is_empty() {
            return self.stop_runtime().await;
        }
        let surviving_ports = connections
            .iter()
            .filter_map(|connection| connection.socks_port)
            .collect::<std::collections::HashSet<_>>();
        let tun_aux_port = desired
            .tun_aux_port
            .filter(|port| surviving_ports.contains(port));
        let tun_enabled = desired.tun_enabled
            && (tun_aux_port.is_some() || connections.iter().any(|connection| connection.primary));
        self.apply_runtime(
            DesiredRuntime {
                generation: current.applied.generation.saturating_add(1),
                profile_id: profile.id,
                socks_enabled: desired.socks_enabled,
                tun_enabled,
                tun_aux_port,
                connections,
                chain: desired.chain,
            },
            profile,
        )
        .await
    }

    /// The server holding the Primary role, if any — the one place this answer is produced.
    #[must_use]
    pub fn current_primary(&self) -> Option<ServerId> {
        self.inner
            .runtime
            .snapshot()
            .desired
            .as_ref()
            .and_then(|desired| desired.primary())
            .map(|connection| connection.server_id)
    }
}
