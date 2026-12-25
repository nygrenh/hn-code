//! [`MasterRuntime`]: startup, the owned task tree and shutdown.
use crate::prelude::*;

use std::{fmt, num::NonZeroUsize, sync::Arc, time::Instant};

use crypto::NoiseKeyPair;
use id_base::MasterId;
use observe_base::tracing::{info, warn};
use runtime_base::TaskOwner;
use session_runtime::{StatusView, Subscription, SubscriptionItem};

use crate::{
    DataDir, MasterPorts, RuntimeCapacities, RuntimeConfig,
    catalog_actor::{CatalogActor, CatalogHandle},
    catalogue::Catalogs,
    delete::Deletions,
    environments::Environments,
    feeds::Feeds,
    janitor,
    models::Resolver,
    open_files::{self, NofileLimit, ProcessNofile},
    pairing::InviteCodes,
    resources::Resources,
    shared::Shared,
    startup,
    supervisor::{ActivityLease, ActorContext, Supervisor},
};

pub use approvals::{ApprovalListing, ArgsRead, ListedApproval, SessionReadout};
pub use choices::{SummaryChoiceReadout, SummaryCost, WriterReadout, WriterReadouts};
pub use queue::SessionQueueFeed;
pub use scratch::{ScratchPart, ScratchProblem, ScratchRange};

mod api;
mod approvals;
mod choices;
mod context;
mod devices;
mod environments;
mod lifecycle;
mod plans;
mod profiles;
mod queue;
mod scratch;
mod sessions;

/// The master runtime: every service of one master process, built from ports only.
///
/// # Task tree
///
/// The runtime owns five task owners: model catalogue fetches, environment captures, the
/// janitor (trash purge, tombstone pruning), the catalog actor, and the supervisor whose
/// own owner holds every session actor. Nothing is detached. [`Self::shutdown`] stops
/// catalogue fetches, captures and the janitor, then the
/// supervisor (draining actors within `actor_shutdown_deadline`), then the catalog
/// actor after it has applied the actors' final summaries. Dropping the runtime
/// without `shutdown` aborts the tasks; the next start recovers through the leases.
///
/// # Async contract of every command
///
/// - **Deadlines:** each catalog call is bounded by `store_op_deadline`; commands routed
///   to an actor are bounded by the actor's own store deadline. The caller owns the
///   request deadline and may drop the future.
/// - **Cancellation:** dropping a future before its catalog transaction commits leaves
///   nothing behind. A command already routed to an actor stays durable. A create
///   dropped between its two transactions leaves a hidden row that the next start
///   finishes or rolls back.
/// - **Atomicity:** single-transaction commands commit with their idempotency record;
///   a retry with the same key replays the stored outcome.
/// - **Ordering:** catalog writes apply in issue order on one writer connection; a
///   session's commands apply in its actor's inbox order.
/// - **Blocking:** key-store and filesystem work runs on the blocking pool.
/// - **Panics:** no command panics on input, storage or operational failure.
pub struct MasterRuntime {
    shared: Arc<Shared>,
    identity: NoiseKeyPair,
    supervisor: Supervisor,
    catalog: CatalogHandle,
    resources: Arc<Resources>,
    models: Arc<Resolver>,
    catalogs: Catalogs,
    environments: Arc<Environments>,
    captures: tokio::sync::Mutex<TaskOwner>,
    deletions: Arc<Deletions>,
    scratch_reads: scratch::ScratchReads,
    supervisor_owner: TaskOwner,
    catalog_owner: TaskOwner,
    janitor_owner: TaskOwner,
    #[cfg(test)]
    create_fault: Option<crate::create::CreateFault>,
    #[cfg(test)]
    delete_fault: Option<crate::delete::DeleteFault>,
}

impl fmt::Debug for MasterRuntime {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MasterRuntime")
            .field("master_id", &self.shared.master_id)
            .field("epoch", &self.shared.epoch)
            .field("dir", &self.shared.dir)
            .finish_non_exhaustive()
    }
}

impl MasterRuntime {
    /// Starts the runtime on a locked data directory (S3-1 §2.1 steps 2-6).
    ///
    /// Steps: load the identity from the key store and check it against `master.db`
    /// (writing the singleton at first start), take the next boot epoch, reconcile the
    /// catalog against `sessions/*` (finishing interrupted creates and deletes),
    /// delete orphan provider secrets, start the catalog actor, the supervisor and the
    /// janitor, then activate sessions that were open at a crash or are not idle.
    /// Before that, `max_open_sessions` is lowered to fit the soft `RLIMIT_NOFILE`
    /// (S3-3 §8.7) with a warning; off unix the check is skipped.
    ///
    /// # Errors
    ///
    /// - `Invalid { field: "max_open_sessions" }`: the open-file limit holds not even
    ///   one session. Nothing was written.
    /// - `IdentityMismatch`: the key store has no identity or another one than
    ///   `master.db` records. Nothing was written.
    /// - `Timeout`, `Catalog`, `KeyStore`, `Io`, `Busy`: reconcile stopped; it is
    ///   idempotent and the next start resumes it.
    ///
    /// # Cancellation
    ///
    /// Dropping the future before it resolves aborts any task started so far. Each
    /// reconcile step is one transaction or one rename, so the catalog stays consistent.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn start(
        dir: DataDir,
        ports: MasterPorts,
        config: RuntimeConfig,
    ) -> Result<Self, Error> {
        Self::start_with_limit(dir, ports, config, &ProcessNofile).await
    }

    /// [`Self::start`] with the open-file limit read from `limit`.
    pub(crate) async fn start_with_limit(
        dir: DataDir,
        ports: MasterPorts,
        config: RuntimeConfig,
        limit: &dyn NofileLimit,
    ) -> Result<Self, Error> {
        let config = open_files::fit(config, limit)?;
        let identity = startup::identity(&ports, &config).await?;
        let parts = config.parts().clone();
        let shared = Arc::new(Shared {
            dir,
            ports,
            config,
            master_id: identity.master_id,
            epoch: identity.epoch,
            feeds: Feeds::new(),
            invite_codes: InviteCodes::default(),
            readers: Default::default(),
        });
        let resources = Arc::new(Resources::new(parts.max_executing_sessions));
        let deletions = Arc::new(Deletions::default());
        let reconciled = startup::reconcile(&shared, &deletions).await?;
        let removed = startup::remove_orphan_secrets(&shared).await?;
        if removed > 0 {
            info!(removed, "orphan provider secrets removed");
        }
        let models = Arc::new(Resolver::new(Arc::clone(&shared), Arc::clone(&resources)));
        let catalogs = Catalogs::new(&shared.ports.catalogs, shared.config.catalog_timing());
        let (catalog_actor, catalog) = CatalogActor::new(Arc::clone(&shared));
        let mut catalog_owner = TaskOwner::new("catalog", NonZeroUsize::MIN);
        catalog_owner
            .spawn("catalog-actor", move |token| catalog_actor.run(token))
            .map_err(|source| Error::runtime(source, "catalog actor not started"))?;
        let (environments, captures) = Environments::load(Arc::clone(&shared)).await?;
        let (supervisor, registry) = Supervisor::new(ActorContext {
            shared: Arc::clone(&shared),
            catalog: catalog.clone(),
            resources: Arc::clone(&resources),
            models: Arc::clone(&models),
            environments: Arc::clone(&environments),
        });
        let mut supervisor_owner = TaskOwner::new("supervisor", NonZeroUsize::MIN);
        supervisor_owner
            .spawn("session-supervisor", move |token| registry.run(token))
            .map_err(|source| Error::runtime(source, "supervisor not started"))?;
        let mut janitor_owner = TaskOwner::new("janitor", NonZeroUsize::MIN);
        let janitor_shared = Arc::clone(&shared);
        let janitor_supervisor = supervisor.clone();
        janitor_owner
            .spawn("janitor", move |token| {
                janitor::run(janitor_shared, janitor_supervisor, token)
            })
            .map_err(|source| Error::runtime(source, "janitor not started"))?;
        for session_id in reconciled.activate {
            if let Err(error) = supervisor.activate(session_id).await {
                warn!(session = %session_id, error = %error, "session not activated at startup");
            }
        }
        info!(master = %shared.master_id, epoch = %shared.epoch, "master runtime started");
        Ok(Self {
            shared,
            identity: identity.keypair,
            supervisor,
            catalog,
            resources,
            models,
            catalogs,
            environments,
            captures: tokio::sync::Mutex::new(captures),
            deletions,
            scratch_reads: scratch::ScratchReads::default(),
            supervisor_owner,
            catalog_owner,
            janitor_owner,
            #[cfg(test)]
            create_fault: None,
            #[cfg(test)]
            delete_fault: None,
        })
    }

    /// The master's Noise identity, for the endpoint's handshakes.
    pub fn identity(&self) -> &NoiseKeyPair {
        &self.identity
    }

    /// The configured capacities that the protocol endpoint must advertise.
    pub fn capacities(&self) -> RuntimeCapacities {
        self.shared.config.capacities()
    }

    /// The native tools in registry order, then the script tool, for `MasterInfo`.
    pub fn offered_tools(&self) -> Vec<OfferedTool> {
        let tools = &self.shared.ports.tools;
        tools
            .native_descriptors()
            .iter()
            .chain(tools.advertised())
            .map(|descriptor| OfferedTool {
                name: descriptor.name().as_str().to_owned(),
                description: descriptor.description().to_owned(),
                effects: descriptor
                    .effects()
                    .iter()
                    .map(|effect| match effect {
                        agent::Effect::ReadWorkspace => work_queue::Effect::ReadWorkspace,
                        agent::Effect::WriteWorkspace => work_queue::Effect::WriteWorkspace,
                        agent::Effect::RunProcess => work_queue::Effect::RunProcess,
                        agent::Effect::Network => work_queue::Effect::Network,
                        agent::Effect::External => work_queue::Effect::External,
                        agent::Effect::Delegates => work_queue::Effect::Delegates,
                    })
                    .collect(),
            })
            .collect()
    }

    /// The master id derived from the identity.
    pub fn master_id(&self) -> MasterId {
        self.shared.master_id
    }

    /// Stops the runtime (S3-1 §5.3 steps 3-6): running model catalogue fetches and
    /// environment captures are cancelled and joined, actors stop claiming, drain within
    /// `actor_shutdown_deadline`, record `interrupted{shutdown}` and close cleanly;
    /// stragglers are aborted and joined. The catalog actor then applies their final
    /// summaries and stops, and the data-directory lock is released.
    ///
    /// # Errors
    ///
    /// `Internal` when a task had to be aborted or failed; every task is joined anyway.
    ///
    /// # Cancellation
    ///
    /// Dropping the future aborts the remaining tasks; the next start recovers.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn shutdown(mut self) -> Result<(), Error> {
        let parts = self.shared.config.parts();
        let fetches = self
            .catalogs
            .shutdown(Instant::now() + parts.store_op_deadline)
            .await;
        let captures = self
            .captures
            .get_mut()
            .shutdown(Instant::now() + parts.store_op_deadline.saturating_mul(2))
            .await;
        let janitor_deadline = Instant::now() + parts.store_op_deadline;
        let swept = self.janitor_owner.shutdown(janitor_deadline).await;
        let supervisor_deadline =
            Instant::now() + parts.actor_shutdown_deadline + parts.store_op_deadline;
        let supervised = self.supervisor_owner.shutdown(supervisor_deadline).await;
        // Closed only after the actors drained: a turn that sees it first fails instead of interrupting.
        self.resources.close();
        let catalog_deadline = Instant::now() + parts.store_op_deadline;
        let catalogued = self.catalog_owner.shutdown(catalog_deadline).await;
        info!("master runtime stopped");
        swept
            .into_result()
            .and(captures.into_result())
            .and(supervised.into_result())
            .and(catalogued.into_result())
            .map_err(|source| Error::runtime(source, "runtime tasks did not stop cleanly"))
            .and(fetches)
    }

    /// The shared state, for tests that drive a service with their own clock.
    #[cfg(test)]
    pub(crate) fn shared(&self) -> &Shared {
        &self.shared
    }

    /// The session supervisor, for tests that drive the janitor themselves.
    #[cfg(test)]
    pub(crate) fn supervisor(&self) -> &Supervisor {
        &self.supervisor
    }

    /// The slots of scratch reads, for tests that hold them back.
    #[cfg(test)]
    pub(crate) fn scratch_slots(&self) -> Arc<tokio::sync::Semaphore> {
        self.scratch_reads.slots()
    }

    /// A session's actor handle, opening it; tests reach the actor past the catalog.
    #[cfg(test)]
    pub(crate) async fn actor_handle(
        &self,
        session_id: id_base::SessionId,
    ) -> Result<session_runtime::SessionHandle, Error> {
        Ok(self.supervisor.activate(session_id).await?.handle)
    }

    /// What the project's sessions ask for their commands' environment.
    #[cfg(test)]
    pub(crate) fn commands_of(
        &self,
        project_id: id_base::ProjectId,
    ) -> Arc<dyn session_runtime::CommandEnvironments> {
        self.environments.commands(project_id)
    }

    /// How many sessions the catalog actor keeps attention state for.
    #[cfg(test)]
    pub(crate) async fn catalog_tracked(&self) -> Option<usize> {
        self.catalog.tracked().await
    }

    /// The model resolver, for title resolution tests.
    #[cfg(test)]
    pub(crate) fn models(&self) -> &Resolver {
        &self.models
    }

    /// Makes the next delete stop at `fault`, as a crash would.
    #[cfg(test)]
    pub(crate) fn set_delete_fault(&mut self, fault: Option<crate::delete::DeleteFault>) {
        self.delete_fault = fault;
    }

    /// Makes the next create stop at `fault`, as a crash would.
    #[cfg(test)]
    pub(crate) fn set_create_fault(&mut self, fault: Option<crate::create::CreateFault>) {
        self.create_fault = fault;
    }
}

/// A tool the master offers to models.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OfferedTool {
    /// The tool name.
    pub name: String,
    /// What the model reads about it.
    pub description: String,
    /// Its declared effects.
    pub effects: Vec<work_queue::Effect>,
}

/// A session subscription. Holding it keeps the session's actor open.
pub struct SessionSubscription {
    inner: Subscription,
    _lease: ActivityLease,
}

impl fmt::Debug for SessionSubscription {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SessionSubscription")
            .field("head_seq", &self.inner.head_seq())
            .finish_non_exhaustive()
    }
}

impl SessionSubscription {
    /// The next item: replay pages, then `Live`, status, deltas and live events.
    ///
    /// # Errors
    ///
    /// `Session` with the actor's kind for a store read failure or deadline.
    ///
    /// # Cancellation
    ///
    /// Cancel-safe between items; no deadline of its own, select against the caller's.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn next(&mut self) -> Result<Option<SubscriptionItem>, Error> {
        self.inner
            .next()
            .await
            .map_err(|source| Error::session(source, "subscription failed"))
    }

    /// The head sequence at registration.
    pub const fn head_seq(&self) -> u64 {
        self.inner.head_seq()
    }

    /// The status at registration.
    pub const fn status(&self) -> StatusView {
        self.inner.status()
    }

    /// Whether committed events are known that `next` has not returned yet.
    pub const fn is_behind(&self) -> bool {
        self.inner.is_behind()
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    const fn assert_send<T: Send>() {}
    assert_send_sync::<MasterRuntime>();
    assert_send_sync::<DataDir>();
    assert_send_sync::<MasterPorts>();
    assert_send_sync::<crate::FeedWatch>();
    assert_send::<SessionSubscription>();
};
