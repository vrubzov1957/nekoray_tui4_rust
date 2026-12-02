//! `AppService`'s WARP methods: the acquire surface and the sidecar prerequisite.
//!
//! Moved out of `app.rs` in iteration 100 (analysis stage 2a) and out of `warp.rs` in the same
//! iteration so neither file carries a module's worth of another's methods.

use tokio_util::sync::CancellationToken;

use super::{
    CatalogReason, ChainHop, ChainRoute, DesiredRuntime, ErrorCode, Event, HashMap, Path,
    PublicError, RuntimeConnection, RuntimeSnapshot, ServerId, ServerSpec, SidecarJob, SidecarLane,
    WarpAcquire, WarpProfileAdded, WarpSecrets, WarpSetup, WarpTunnelKind, jitter, member_hop,
    now_ms, pin_candidate, probe, require_warp_tos, sidecar_keep_set,
};

/// The WARP surface: the acquire path, and the sidecar prerequisite.
///
/// Two things live here, and between them they are the whole of what the control layer knows about
/// WARP (`ADR-0117`): the **acquire** operations the `a` modal, the CLI and the API call, and the
/// single hook that makes a `WGx`/`MASQUEx` node connectable. Everything else — connect, test, delete,
/// reorder, pin — is the ordinary server path, because a WARP node **is** an ordinary server.
impl crate::app::AppService {
    /// Build the acquire surface over this instance's handles.
    ///
    /// The actor that owns the sidecars is **not** rebuilt: [`WarpEngineHandle`] lives in [`Inner`]
    /// for the life of the process (`ADR-0080` decision 2), and this is a thin set of file-and-database
    /// operations beside it.
    #[must_use]
    pub(crate) fn warp_acquire(&self) -> WarpAcquire {
        WarpAcquire::new(
            self.inner.cfg.paths.clone(),
            self.inner.db.clone(),
            self.inner.cfg.warp_xray_resolver.clone(),
            self.inner.cfg.app_config.clone(),
        )
    }

    /// Bring the sidecar a **node** is built by up, if it is built by one.
    ///
    /// The pivot's **transparent prerequisite** (`ADR-0117`): a `WGx`/`MASQUEx` node's peer is a local
    /// sidecar this product owns, so reaching that node means making sure the sidecar is running.
    /// Doing it here rather than in the interface is what lets the WARP group be an ordinary group:
    /// `Enter`, `+`, `shift+<n>` and `l`/`s` need no WARP branch anywhere, because the only thing they
    /// call is this, `connect_primary` or `toggle_aux`.
    ///
    /// It takes a **spec**, not a row id, because the spec is the authoritative statement of "this
    /// node is built by that sidecar": it is written when the row is created, it survives the row not
    /// having been read yet, and it is what every data path already has in hand.
    ///
    /// A no-op for every ordinary row: `secrets_from_spec` answers `None` and nothing is read, started
    /// or waited for. That is the whole cost of the hook on a VLESS connect.
    ///
    /// # Errors
    ///
    /// Whatever the actor reports — including [`ErrorCode::WarpEngineUnavailable`] when the engine is
    /// not installed, which is the answer a connect to a `WGx`/`MASQUEx` node on a machine without `xray`
    /// should give.
    pub(crate) async fn ensure_sidecar_for(
        &self,
        server_id: Option<ServerId>,
        spec: &ServerSpec,
        stored_backend: neko_domain::RequiredBackend,
        hop: Option<ChainHop>,
        is_primary: bool,
    ) -> Result<Option<u16>, PublicError> {
        self.ensure_sidecar_for_lane(
            server_id,
            spec,
            stored_backend,
            hop,
            is_primary,
            SidecarLane::Interactive,
            CancellationToken::new(),
        )
        .await
    }

    /// The measurement lane's prerequisite (`ADR-0264`).
    ///
    /// Identical to [`Self::ensure_sidecar_for`] except for the queue it uses: a sweep's starts must
    /// not delay a user's connect, and a user's connect must not be delayed by a sweep. Both call the
    /// same actor and share the same per-node registry, so a node already up is reused either way.
    pub(crate) async fn ensure_sidecar_for_test(
        &self,
        server_id: Option<ServerId>,
        spec: &ServerSpec,
        stored_backend: neko_domain::RequiredBackend,
        hop: Option<ChainHop>,
        is_primary: bool,
        cancellation: CancellationToken,
    ) -> Result<Option<u16>, PublicError> {
        self.ensure_sidecar_for_lane(
            server_id,
            spec,
            stored_backend,
            hop,
            is_primary,
            SidecarLane::Bulk,
            cancellation,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn ensure_sidecar_for_lane(
        &self,
        server_id: Option<ServerId>,
        spec: &ServerSpec,
        stored_backend: neko_domain::RequiredBackend,
        hop: Option<ChainHop>,
        is_primary: bool,
        lane: SidecarLane,
        cancellation: CancellationToken,
    ) -> Result<Option<u16>, PublicError> {
        // One answer for every kind of node: a WARP transport, an AmneziaWG tunnel, or an ordinary
        // node whose **stored** engine needs a sidecar (`ADR-0209`, `ADR-0210`, `ADR-0212`). The
        // question is asked of the spec plus the stored backend, because the spec alone would
        // silently re-engine a compatibility row written before the classifier changed
        // (`ADR-0213`).
        let Some(job) = crate::warp::sidecar_job_for(spec, stored_backend, is_primary) else {
            return Ok(None);
        };
        // The node's own TLS name, when it has one; the actor resolves the other three levels
        // (`ADR-0203`).
        let profile_sni = crate::warp::sni_from_spec(spec);
        // The key is the node's id when the caller has one and the tunnel's address otherwise: both
        // are 1:1 with "which node this sidecar is for", and the actor is idempotent per key.
        let key = server_id
            .map(|id| id.to_string())
            .unwrap_or_else(|| format!("spec:{}:{}", spec.endpoint().host, spec.endpoint().port));
        // The **port comes back** (`ADR-0118`): a node's sidecar listens on an OS-chosen loopback
        // port, so there is nothing to pass down and nothing to collide on. A node that is already up
        // answers with the port it is already listening on.
        let started = match lane {
            SidecarLane::Interactive => self.inner.warp.up_spec(&key, job, hop, profile_sni).await,
            SidecarLane::Bulk => {
                self.inner
                    .warp
                    .up_spec_bulk(&key, job, hop, profile_sni, cancellation)
                    .await
            }
        };
        let port = started.map_err(|mut error| {
            // Keep the actor's own detail — `variants tried — wg:…: unreachable` is the one
            // sentence that says *what* did not answer, and replacing it with a generic
            // wrapper is how the first report of a dead peer lost its endpoint.
            let context = format!("the sidecar for node {key} could not be started");
            error.detail = Some(match error.detail.take() {
                Some(detail) if !detail.trim().is_empty() => format!("{detail}; {context}"),
                _ => context,
            });
            error
        })?;
        Ok(Some(port))
    }

    /// The same prerequisite, asked by row id — the shape the two connect paths have in hand.
    ///
    /// # Errors
    ///
    /// As [`Self::ensure_sidecar_for`], plus [`ErrorCode::NotFound`] when the row has vanished between
    /// the caller's compatibility check and this read.
    pub(crate) async fn ensure_node_sidecar(
        &self,
        server_id: ServerId,
        hop: Option<ChainHop>,
        is_primary: bool,
    ) -> Result<(), PublicError> {
        let stored = self
            .inner
            .db
            .get_server(server_id)
            .await?
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "server not found"))?;
        self.ensure_sidecar_for(
            Some(server_id),
            &stored.spec,
            stored.summary.required_backend,
            hop,
            is_primary,
        )
        .await
        .map(|_| ())
    }

    /// The hop a sidecar carries while a chain is **applied** (`CD-04`).
    ///
    /// Read from the runtime's own snapshot: intent lives in `desired.chain` and the `epoch` in
    /// `applied.chain`. `None` when no chain is applied, which is what keeps `chain = off` — and
    /// `S-A`, intent on with no Primary — starting a sidecar identical to the ordinary one (`R3`).
    pub(crate) fn current_chain_hop(&self) -> Option<ChainHop> {
        let snapshot = self.inner.runtime.snapshot();
        let epoch = snapshot.applied.chain.as_ref()?.epoch;
        let desired = snapshot.desired.as_ref()?;
        let session = desired.chain.as_ref()?;
        // A `chain-in` exists only when a Primary is in the plan (`CD-15`).
        desired.primary()?;
        Some(ChainHop::from_route(
            &ChainRoute::from_session(session),
            epoch,
        ))
    }

    /// The hop a node's sidecar carries under the **applied** plan (`CD-04`).
    ///
    /// `None` for the Primary's own sidecar — it dials its node directly, and chaining it through its
    /// own `chain-in` would be a loop — and for every node when no chain is applied. The connect and
    /// test paths know a node's id but not its role in the plan, so the role is read here;
    /// `load_runtime_specs` reads it from the plan it is compiling instead.
    pub(crate) fn sidecar_hop_for_node(&self, server_id: ServerId) -> Option<ChainHop> {
        let snapshot = self.inner.runtime.snapshot();
        let is_primary = snapshot
            .desired
            .as_ref()
            .and_then(|desired| desired.primary())
            .is_some_and(|primary| primary.server_id == server_id);
        if is_primary {
            return None;
        }
        self.current_chain_hop()
    }

    /// The hop a plan **being applied** attaches, computed from the plan itself rather than from the
    /// snapshot, because the snapshot still describes the previous apply.
    ///
    /// The `epoch` here is the one currently applied (or `0` when none is). The apply decides the new
    /// one, so a moved `epoch` is reconciled **after** the apply by [`Self::reconcile_chain_sidecars`].
    pub(crate) fn chain_hop_for(&self, desired: &DesiredRuntime) -> Option<ChainHop> {
        let session = desired.chain.as_ref()?;
        desired.primary()?;
        let epoch = self
            .inner
            .runtime
            .snapshot()
            .applied
            .chain
            .map_or(0, |chain| chain.epoch);
        Some(ChainHop::from_route(
            &ChainRoute::from_session(session),
            epoch,
        ))
    }

    /// The internal `mega-in` port of every third-level child in a plan **about to be applied**
    /// (`ADR-0248`).
    ///
    /// Asked before the sidecars start, because a sidecar-carried child keeps the chain by dialling
    /// that port from inside its own config. The coordinator chooses and remembers; the apply that
    /// follows asks the same allocator with the same memory and therefore sees the same numbers.
    ///
    /// An empty answer is the ordinary case: no chain intent, or no third level.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::PortBusy`] when the `chain-in` window holds no room for another child.
    pub(crate) async fn mega_in_for_sidecars(
        &self,
        desired: &DesiredRuntime,
    ) -> Result<HashMap<u16, u16>, PublicError> {
        if desired.chain.is_none() || desired.mega().next().is_none() {
            return Ok(HashMap::new());
        }
        self.inner.runtime.reserve_mega_in(desired).await
    }

    /// The hop one plan member's sidecar carries (`CD-04`, `ADR-0248`).
    ///
    /// Three answers, and the role — not the position — decides:
    ///
    /// * the **Primary** never hops: chaining it through its own `chain-in` would be a loop;
    /// * a **third-level child** hops into its **parent AUX's** `mega-in`, because the parent's own
    ///   outbound already carries the hop into the Primary;
    /// * an **AUX** hops into the Primary's `chain-in`.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::SidecarUnreachable`] when a chained child has no internal port yet. Starting its
    /// sidecar without one would dial the node directly, outside the chain, and that is the one
    /// outcome the chain track exists to prevent — so the caller treats it as a member that could
    /// not be started, never as a member to start un-hopped.
    pub(crate) fn member_sidecar_hop(
        &self,
        desired: &DesiredRuntime,
        connection: &RuntimeConnection,
        mega_ins: &HashMap<u16, u16>,
        aux_hop: Option<ChainHop>,
    ) -> Result<Option<ChainHop>, PublicError> {
        let epoch = self
            .inner
            .runtime
            .snapshot()
            .applied
            .chain
            .map_or(0, |chain| chain.epoch);
        member_hop(desired, connection, mega_ins, aux_hop, epoch)
    }

    /// Restart the chained sidecars after an apply whose `epoch` advanced (`CD-09`).
    ///
    /// `up_spec`'s digest covers the `epoch` (`CD-24`), so re-running the start with the new one is
    /// what moves a sidecar the Primary restart left pointing at a listener that is gone. Only the
    /// **AUX** sidecars are reconciled: the Primary's is deliberate and un-chained. Best-effort — a
    /// sidecar that will not restart is logged, not raised — because the apply it belongs to has
    /// already succeeded.
    pub(crate) async fn reconcile_chain_sidecars(&self, snapshot: &RuntimeSnapshot) {
        if snapshot.applied.chain.is_none() {
            return;
        }
        let Some(hop) = self.current_chain_hop() else {
            return;
        };
        let Some(desired) = snapshot.desired.clone() else {
            return;
        };
        for connection in desired.aux() {
            if let Err(error) = self
                .ensure_node_sidecar(connection.server_id, Some(hop.clone()), false)
                .await
            {
                self.inner
                    .events
                    .log(
                        "debug",
                        format!(
                            "a chained WARP sidecar was not re-started: {}",
                            error.message
                        ),
                    )
                    .await;
            }
        }
    }

    /// The node ids the **current** plan carries, plus an interactive connect whose plan is being
    /// prepared, in the spelling the sidecar registry uses.
    ///
    /// The second half closes the window between [`crate::app::AppService::connect_primary`] starting
    /// the engine and publishing the plan that names it (`ADR-0262`). Without it a probe finishing in
    /// that window sees the node "outside the plan" and stops the engine the connect is about to use.
    pub(crate) fn plan_sidecar_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> =
            self.inner
                .runtime
                .snapshot()
                .desired
                .map_or_else(Vec::new, |desired| {
                    desired
                        .connections
                        .iter()
                        .map(|connection| connection.server_id.to_string())
                        .collect()
                });
        let pinned = self
            .inner
            .pinned_sidecars
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for id in pinned.keys() {
            let key = id.to_string();
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        keys
    }

    /// Stop the engine of one finished probe, and nothing else (`ADR-0262`).
    ///
    /// Called by the dropped [`crate::app::ProbeLease`] when it was the **last** owner of the node.
    /// It is deliberately not a `retain`: a sweep-wide keep-set computed from one sweep's in-flight
    /// set stopped the engines of every other concurrent sweep (iteration 106). A plan node is never
    /// stopped here even if its id is the one being measured, because the user is connected through
    /// it.
    pub(crate) async fn release_probe_sidecar(&self, server_id: ServerId) {
        let key = server_id.to_string();
        if self.plan_sidecar_keys().iter().any(|plan| plan == &key) {
            return;
        }
        if let Err(error) = self.inner.warp.stop_keys(vec![key]).await {
            self.inner
                .events
                .log(
                    "debug",
                    format!("a finished probe's sidecar did not stop: {}", error.message),
                )
                .await;
        }
    }

    /// Stop every WARP sidecar the plan is **not** using (`ADR-0118`).
    ///
    /// The lifecycle half of the ephemeral-port model: a sidecar exists for a node the plan carries
    /// (or a node a test is measuring right now) and nothing else. Called after every plan apply and
    /// after every test operation, so a latency sweep over twenty rows cannot leave twenty processes
    /// behind — which is what a one-shot `retain` at start-up could never fix.
    ///
    /// Best-effort: a sidecar that refuses to stop is logged, not raised. It holds no port anybody
    /// else can want (the ports are OS-chosen), so the honest answer is a warning rather than a failed
    /// connect.
    pub(crate) async fn retain_warp_sidecars(&self, keep: &[String]) {
        // The plan's nodes plus **every** node a live probe is measuring in this process. The union
        // is process-wide (`ADR-0262`): a sweep that ended must not stop the engine another sweep is
        // still dialling.
        let keep = sidecar_keep_set(keep.to_vec(), self.inner.tests.active_ids().await);
        if let Err(error) = self.inner.warp.retain(keep.clone()).await {
            self.inner
                .events
                .log(
                    "debug",
                    format!(
                        "a WARP sidecar outside the plan did not stop: {}",
                        error.message
                    ),
                )
                .await;
        }
        // The overlay follows the same boundary: a sidecar that is gone is not a session, and a
        // sidecar that survived is one even when this apply did not start it itself (`ADR-0219`).
        self.sync_live_sidecars(&keep).await;
    }

    /// Publish the live facts of the sidecars among `keys` that are still running (`ADR-0219`).
    ///
    /// The actor, not the caller, is the authority: an entry in `keep` that has already exited is
    /// absent here, which is what removes a claim about a session that no longer exists. The overlay
    /// itself is in memory and has no revision; the observed code is written to the row through
    /// [`Self::persist_live_colo`], which pays one database write only when it changed.
    pub(crate) async fn sync_live_sidecars(&self, keys: &[String]) {
        let Ok(live) = self.inner.warp.live_ports(keys.to_vec()).await else {
            return;
        };
        let entries: Vec<neko_domain::ServerLive> = live
            .into_iter()
            .filter_map(|sidecar| {
                // Keys are a node id for every connect and every plan (the one exception is the
                // acquire panel's `spec:`/`scan:` probes, which are not rows and must not publish).
                let server_id = sidecar.key.parse().ok()?;
                Some(neko_domain::ServerLive {
                    server_id,
                    via: sidecar.via,
                    colo: sidecar.colo,
                })
            })
            .collect();
        // The observation is a measurement of the session, so it belongs on the row as well: losing
        // it on disconnect is what made the table fall back to an older code (`ADR-0219`). The write
        // is skipped unless the code changed since this process last wrote it, so a healthy session
        // costs nothing on the 20 s pass.
        for entry in &entries {
            if let Some(colo) = entry.colo.as_deref() {
                self.persist_live_colo(entry.server_id, colo).await;
            }
        }
        if self.inner.catalog.set_live(entries.clone()).await {
            self.inner.events.emit(Event::ServerLive { entries }).await;
        }
    }

    /// Re-read the labelled group's catalogue after a row write, and tell the interface.
    ///
    /// `add_generated`/`add_import` write a `servers` row straight through `neko-store`, and what the
    /// interface reads is the service's **catalogue cache** — a cache [`Self::catalog`] only refills
    /// when the *active* group changes or when a mutating operation asks for it. A row write from the
    /// `a` modal is neither. So the node the modal had just created stayed out of the table until the
    /// user switched groups and back.
    ///
    /// Reloading here also emits [`neko_domain::Event::CatalogInvalidated`], which is the ordinary way
    /// the interface learns a group's contents moved — so a remote client is told without another
    /// round trip, and an embedded one before the next frame.
    ///
    /// Silent on failure: the row is written either way, and failing an acquire because a *cache*
    /// could not be refilled would report a write that succeeded as one that did not.
    pub(crate) async fn reload_warp_group(&self) {
        let Ok(groups) = self.inner.db.list_groups().await else {
            return;
        };
        let Some(group) = groups.iter().find(|group| group.warp_label) else {
            return;
        };
        let _ = self.reload_catalog(group.id, CatalogReason::Mutation).await;
    }

    /// What this machine can acquire, and what it already has (`GET /v1/warp`).
    ///
    /// # Errors
    ///
    /// Whatever the database reports. An engine that does not resolve is not an error — "xray is not
    /// installed" is the answer the caller asked for.
    pub async fn warp_status(&self) -> Result<crate::warp::WarpStatus, PublicError> {
        self.warp_acquire().status().await
    }

    /// Register a device and write it as an ordinary MASQUE node.
    ///
    /// The terms gate is the **caller's**: `POST /v1/warp/setup` refuses before this runs and the CLI
    /// checks its own `--accept-tos`, so there is no flag to thread here. Registering a device accepts
    /// Cloudflare's terms and the acceptance is the user's (handbook §11.4).
    ///
    /// # Errors
    ///
    /// Whatever the registration or the row write reports.
    pub async fn warp_setup(&self, via: Option<&str>) -> Result<WarpSetup, PublicError> {
        self.ensure_runtime_free()?;
        let setup = self.warp_acquire().setup(via).await?;
        self.reload_warp_group().await;
        Ok(setup)
    }

    /// Register a fresh Cloudflare device and write it as a self-contained node (`ADR-0101`).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WarpTosRequired`] before any request leaves the machine, plus whatever the
    /// registration or the row write reports.
    pub async fn warp_profile_add_generated(
        &self,
        transport: WarpTunnelKind,
        via: Option<&str>,
        accept_tos: bool,
    ) -> Result<WarpProfileAdded, PublicError> {
        self.ensure_runtime_free()?;
        // The gate, and the only copy of it on this path. The TUI's add modal, the HTTP handler and
        // any future caller all arrive here, so a second check anywhere else would be a second rule to
        // keep in step — and the one that drifted would be the one that let a request out. Registering
        // a device accepts Cloudflare's terms, and the acceptance is the user's (handbook §11.4): a
        // default of `true` anywhere would be this code accepting on their behalf, so nothing leaves
        // the machine until the flag is set. The CLI keeps its own `require_tos` because it calls the
        // acquire surface directly, one layer below this.
        require_warp_tos(accept_tos)?;
        let added = self.warp_acquire().add_generated(transport, via).await?;
        // The row was written through the ordinary insert; the group's readers hear it the ordinary
        // way.
        self.reload_warp_group().await;
        Ok(added)
    }

    /// Add a node from a `wg-quick`/`AmneziaWG` `.conf` on this machine (`ADR-0100`).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::ParseFailed`] for a file that is not a config,
    /// [`ErrorCode::WarpProfileImportRejected`] for one that is not a WARP profile, and
    /// [`ErrorCode::NotFound`] when the path does not exist.
    pub async fn warp_profile_add_import(
        &self,
        path: &Path,
    ) -> Result<WarpProfileAdded, PublicError> {
        self.ensure_runtime_free()?;
        let added = self.warp_acquire().add_import(path).await?;
        self.reload_warp_group().await;
        Ok(added)
    }

    /// Forget this machine's WARP material: the labelled group, its nodes, and the legacy files.
    ///
    /// Answers how many nodes went with it, so the caller can report something more useful than
    /// "done".
    ///
    /// # Errors
    ///
    /// Whatever the database reports.
    pub async fn warp_forget(&self) -> Result<usize, PublicError> {
        self.ensure_runtime_free()?;
        let removed = self.warp_acquire().forget().await?;
        self.reload_warp_group().await;
        Ok(removed)
    }

    /// The devices the acquire panel can combine with a measured endpoint (`ADR-0217`).
    ///
    /// # Errors
    ///
    /// Whatever the store reports.
    pub async fn warp_devices(&self) -> Result<Vec<neko_domain::WarpDeviceSummary>, PublicError> {
        self.warp_acquire().list_devices().await
    }

    /// Register a fresh Cloudflare device and store it without writing a node (`ADR-0217`).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WarpTosRequired`] before any request leaves the machine, plus the registration
    /// and the store.
    pub async fn warp_device_create(
        &self,
        transport: WarpTunnelKind,
        via: Option<&str>,
        accept_tos: bool,
    ) -> Result<neko_domain::WarpDeviceSummary, PublicError> {
        require_warp_tos(accept_tos)?;
        self.warp_acquire().create_device(transport, via).await
    }

    /// Store a device from a `.conf` without writing a node (`ADR-0217`).
    ///
    /// # Errors
    ///
    /// As [`Self::warp_profile_add_import`], plus the store.
    pub async fn warp_device_import(
        &self,
        path: &Path,
    ) -> Result<neko_domain::WarpDeviceSummary, PublicError> {
        self.warp_acquire().import_device(path).await
    }

    /// Delete a device row and its measurements. Nodes are snapshots and stay (`ADR-0217`).
    ///
    /// # Errors
    ///
    /// Whatever the store reports.
    pub async fn warp_device_delete(&self, id: &str) -> Result<(), PublicError> {
        self.warp_acquire().delete_device(id).await
    }

    /// The measured endpoints of one device, best first within each colo class.
    ///
    /// # Errors
    ///
    /// Whatever the store reports; an unknown device is `NotFound`.
    pub async fn warp_endpoints(
        &self,
        device_row_id: &str,
    ) -> Result<Vec<neko_domain::WarpEndpointSummary>, PublicError> {
        self.warp_acquire().endpoints(device_row_id).await
    }

    /// Stop an in-flight acquire-panel scan (`ADR-0217`).
    ///
    /// The scan checks the flag between candidates and stops every `scan:` sidecar on its way out;
    /// this call itself returns immediately so the interface remains responsive.
    pub fn warp_scan_cancel(&self) {
        self.inner
            .warp_scan_cancel
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Measure one small batch of endpoint candidates for a device and store what answered.
    ///
    /// The order is the global shuffle of [`neko_runtime::warp::scan::ScanSpace`]; `round` is how
    /// many batches this panel has already measured, so "next" resumes instead of repeating. Each
    /// candidate is a real sidecar through the product's own `up_spec` with a one-endpoint pin, one
    /// `cdn-cgi/trace` for colo and latency, then the sidecar is stopped. A candidate that did not
    /// answer is not stored.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::NotFound`] for an unknown device,
    /// [`ErrorCode::InvalidArgument`] for a `MASQUE` device (this iteration scans `WireGuard` only), and
    /// the store's errors. A failed candidate is not an error.
    pub async fn warp_scan_endpoints(
        &self,
        device_row_id: &str,
        batch: usize,
        seed: u64,
        round: usize,
        clear: bool,
    ) -> Result<Vec<neko_domain::WarpEndpointSummary>, PublicError> {
        let acquire = self.warp_acquire();
        let (record, secrets) = acquire.device_material(device_row_id).await?;
        let WarpSecrets::WireGuard(material) = &secrets else {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                "MASQUE endpoint scanning is not part of this build",
            )
            .detail(
                "the endpoint pool is a WireGuard measurement; a MASQUE device has two fixed \
                 addresses and is scanned by a later step (ADR-0217)",
            ));
        };
        // `clear` belongs to a scan that will actually run: erasing a MASQUE device's rows before
        // refusing would be a write the user did not ask for.
        if clear {
            acquire
                .clear_measurements(&record.summary.device_id)
                .await?;
        }
        let ports = if material.account.endpoint_ports.is_empty() {
            neko_runtime::warp::wgconf::REGISTERED_ENDPOINT_PORTS.to_vec()
        } else {
            material.account.endpoint_ports.clone()
        };
        let mut space = neko_runtime::warp::scan::ScanSpace::for_device(&ports, seed);
        let mut candidates = Vec::new();
        for _ in 0..=round {
            candidates = space.next_batch(batch);
        }
        self.inner
            .warp_scan_cancel
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let mut measured = Vec::new();
        let mut keys: Vec<String> = Vec::new();
        for candidate in candidates {
            if self
                .inner
                .warp_scan_cancel
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                break;
            }
            let key = format!("scan:{}:{}", record.summary.device_id, candidate.label());
            keys.push(key.clone());
            let pinned = pin_candidate(&secrets, &candidate);
            let port = match self
                .inner
                .warp
                .up_spec(&key, SidecarJob::Warp(Box::new(pinned)), None, None)
                .await
            {
                Ok(port) => port,
                Err(error) => {
                    tracing::debug!(target: "warp", endpoint = %candidate.label(), message = %error.message, "scan candidate did not tunnel");
                    let _ = self.inner.warp.stop_keys(vec![key]).await;
                    jitter().await;
                    continue;
                }
            };
            let socks: std::net::SocketAddr = ([127, 0, 0, 1], port).into();
            let report = probe(&key, socks, now_ms()).await;
            // Only a real tunnel with an answer is listed (`ADR-0217`): an edge that answered but
            // reported `warp=off` did not carry the device, and a candidate nobody reached has no
            // ping to rank. This is the whole filter — the expensive service suite belongs to the
            // tester, not to an acquisition scan.
            if report.verdict.is_tunnelled()
                && let Some(latency_ms) = report.latency_ms
            {
                measured.push(neko_domain::WarpEndpointSummary {
                    address: candidate.address.clone(),
                    port: candidate.port,
                    colo: report.colo.clone(),
                    latency_ms: Some(latency_ms),
                    measured_at_ms: now_ms(),
                });
            }
            let _ = self.inner.warp.stop_keys(vec![key]).await;
            jitter().await;
        }
        // A cancel that landed between candidates leaves every remaining key stopped; the sweep is
        // idempotent, so doing it again is the safe way to cover an early return.
        let _ = self.inner.warp.stop_keys(keys).await;
        acquire
            .record_measurements(
                &record.summary.device_id,
                &measured,
                Some(&seed.to_string()),
            )
            .await?;
        acquire.endpoints(device_row_id).await
    }

    /// Write one node from a device and one measured endpoint (`ADR-0217`).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WarpEndpointDuplicate`] when that pair already has a node, plus the store's.
    pub async fn warp_accept_endpoint(
        &self,
        device_row_id: &str,
        endpoint: neko_domain::WarpEndpointSummary,
    ) -> Result<WarpProfileAdded, PublicError> {
        let added = self
            .warp_acquire()
            .accept_endpoint(device_row_id, &endpoint)
            .await?;
        self.reload_warp_group().await;
        Ok(added)
    }
}
