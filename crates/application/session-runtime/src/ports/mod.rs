//! The ports master-runtime provides to an actor.
use crate::prelude::*;

use std::{fmt, sync::Arc, time::Duration};

use agent::{ModelProvider, ToolComposition};
use base::BoxFuture;
use blobs::{BlobEntry, GcReport, GcRequest};
use exec::CommandExecutor;
use folder::ChangeTracker;
use id_base::ServerAddress;
use runtime_base::BlockingPool;
use session::{
    ModelChoice, SessionStore,
    re_exports::{BlobRef, MediaType, ProfileId},
};
use turn_engine::ContextBudget;

pub use asker::{Asker, WorkAgent, WorkGroup, WorkOrigin};
pub use environment::{BaselineEnvironment, CommandEnvironments};
pub use model::{ModelPlace, ModelPurpose, ModelRequest};
pub use named::{ModelUnusable, NamedModel};
pub use physical::PhysicalOperations;
pub use project::ProjectWorkspace;
pub use spool::{SessionSpool, SessionSpools, SpoolKey};
pub use store_blobs::StoreBlobs;

mod asker;
mod environment;
mod model;
mod named;
mod physical;
mod project;
mod spool;
mod store_blobs;

/// The media type of text blobs.
pub(crate) const TEXT_MEDIA_TYPE: &str = "text/plain";

/// A held master resource; dropping it releases the resource.
pub struct ResourcePermit {
    // Never read: dropping it is what releases the resource.
    _guard: Box<dyn Send + Sync>,
}

impl ResourcePermit {
    /// Wraps whatever releases the resource on drop, such as a semaphore permit.
    pub fn new(guard: impl Send + Sync + 'static) -> Self {
        Self {
            _guard: Box::new(guard),
        }
    }
}

impl fmt::Debug for ResourcePermit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ResourcePermit")
    }
}

/// Master-level resources: `session-active` and the slots of the model servers.
///
/// An open, object-safe port owned by master-runtime (S3-1 §2.2, §2.4). The actor never
/// asks for `process`: the executor's own slots bound processes (decision E-P4-1).
///
/// # Deadlines and cancellation
///
/// `work_permit` waits without a deadline; the caller drops it on Stop or shutdown.
/// Dropping the future before it resolves acquires nothing.
pub trait MasterResources: Send + Sync {
    /// Waits until `asker` may work: one permit of `session-active`. Work of persons goes
    /// first, then groups in turn.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Port`] when no more work may start, as in a master shutdown. Nothing is
    /// held after an error.
    fn work_permit(&self, asker: Asker) -> BoxFuture<'_, Result<ResourcePermit, Error>>;

    /// Returns a place for `request` that has not joined the queue yet.
    fn model_place(&self, request: ModelRequest) -> Box<dyn ModelPlace>;
}

/// A resolved model for one turn.
#[derive(Clone)]
pub struct ResolvedModel {
    /// What the claim records.
    pub choice: ModelChoice,
    /// The server its requests go to.
    pub server: ServerAddress,
    /// The server's limit from a sent request to its first event.
    pub first_event_max: Duration,
    /// The provider for the turn's rounds.
    pub provider: Arc<dyn ModelProvider>,
    /// The context budget of the profile.
    pub budget: ContextBudget,
    /// The system prompt, the same in every mode.
    pub system: Option<String>,
}

impl fmt::Debug for ResolvedModel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ResolvedModel")
            .field("choice", &self.choice)
            .field("server", &self.server)
            .field("first_event_max", &self.first_event_max)
            .field("budget", &self.budget)
            .field("system_bytes", &self.system.as_ref().map(String::len))
            .finish_non_exhaustive()
    }
}

/// Resolves a turn's profile through the catalog and builds its provider.
///
/// An open, object-safe port owned by master-runtime. The actor bounds the call by
/// `store_op_deadline` and drops it on Stop or shutdown.
pub trait ModelResolver: Send + Sync {
    /// Resolves `profile`, the turn override or else the session default.
    ///
    /// `Ok(None)` means no usable profile: the claim then fails the turn `no_profile`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Port`] on an operational catalog or key-store failure; the item
    /// stays queued and is retried at the next scheduling pass.
    fn resolve(
        &self,
        profile: Option<ProfileId>,
    ) -> BoxFuture<'_, Result<Option<ResolvedModel>, Error>>;

    /// Resolves a model that was chosen earlier, and says why it can no longer be used. The
    /// default implementation knows a removed profile and one that names another model.
    ///
    /// # Errors
    ///
    /// As [`Self::resolve`]. A missing key or a broken profile is an answer, not an error.
    fn resolve_named<'a>(
        &'a self,
        model: &'a ModelChoice,
    ) -> BoxFuture<'a, Result<NamedModel, Error>> {
        Box::pin(async move {
            let found = self.resolve(Some(model.profile_id)).await?;
            Ok(NamedModel::of(model, found))
        })
    }

    /// Resolves the profile for a title job: the master's title profile, else
    /// `session_default`. The default implementation resolves `session_default`.
    ///
    /// # Errors
    ///
    /// As [`Self::resolve`]; the title item then fails, the session does not.
    fn resolve_title(
        &self,
        session_default: Option<ProfileId>,
    ) -> BoxFuture<'_, Result<Option<ResolvedModel>, Error>> {
        self.resolve(session_default)
    }
}

/// Writes session blobs: long text, tool arguments, diffs (S3-1 §2.13).
///
/// An open, object-safe port; [`StoreBlobs`] adapts a `BlobStore`. The blob is durable
/// when the future resolves, before the referencing event commits.
pub trait SessionBlobs: Send + Sync {
    /// Stores `bytes` as a blob of `media_type`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Blob`] on a storage failure or a broken bound. Dropping the future
    /// leaves at most an unreferenced blob.
    fn put(&self, media_type: MediaType, bytes: Vec<u8>) -> BoxFuture<'_, Result<BlobRef, Error>>;

    /// Stores `text` as a `text/plain` blob.
    ///
    /// # Errors
    ///
    /// As [`Self::put`].
    fn put_text(&self, text: String) -> BoxFuture<'_, Result<BlobRef, Error>> {
        match MediaType::new(TEXT_MEDIA_TYPE) {
            Ok(media_type) => self.put(media_type, text.into_bytes()),
            Err(source) => Box::pin(async move {
                Err(session_runtime_err!(Internal, "invalid media type", source))
            }),
        }
    }

    /// Reads at most `max_bytes` from the start of `blob`; `Ok(None)` when this port
    /// cannot read blobs. The default reads nothing.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Blob`] when the blob is missing, its size differs, or the read
    /// failed. No side effects.
    fn read_prefix(
        &self,
        _blob: &BlobRef,
        _max_bytes: usize,
    ) -> BoxFuture<'_, Result<Option<Vec<u8>>, Error>> {
        Box::pin(async { Ok(None) })
    }

    /// Reads a bounded range of an authorized blob.
    /// # Errors
    /// Blob errors leave storage unchanged.
    fn read_range(
        &self,
        _blob: &BlobRef,
        _offset: u64,
        _len: usize,
    ) -> BoxFuture<'_, Result<Option<Vec<u8>>, Error>> {
        Box::pin(async { Ok(None) })
    }

    /// Lists the stored blobs in no particular order; the default lists none.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Blob`] when listing failed. No side effects.
    fn list(&self) -> BoxFuture<'_, Result<Vec<BlobEntry>, Error>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    /// Runs `BlobStore::collect_garbage` on the store [`Self::put`] writes through, so
    /// a put of the same content is never lost to it; the default removes nothing.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Blob`] when a removal failed; blobs removed before it stay removed.
    fn collect_garbage(&self, _request: GcRequest) -> BoxFuture<'_, Result<GcReport, Error>> {
        Box::pin(async { Ok(GcReport::default()) })
    }
}

/// Everything an actor runs against. Adapters are composed by the binary.
#[derive(Clone)]
pub struct SessionPorts {
    /// Opens the session database.
    pub store: Arc<dyn SessionStore>,
    /// Master-level resources.
    pub resources: Arc<dyn MasterResources>,
    /// Retained physical native work across actor replacements.
    pub operations: PhysicalOperations,
    /// Profiles and providers.
    pub models: Arc<dyn ModelResolver>,
    /// Session blobs.
    pub blobs: Arc<dyn SessionBlobs>,
    /// The tools offered to the model.
    pub tools: Arc<ToolComposition>,
    /// Records which files of the project folder a turn changed.
    pub tracker: Arc<dyn ChangeTracker>,
    /// Runs `run_command` and `Execute` processes; its slots bound processes.
    pub executor: Arc<dyn CommandExecutor>,
    /// What `run_command` processes run with; `Execute` always gets the baseline.
    pub environment: Arc<dyn CommandEnvironments>,
    /// Output spools of running processes.
    pub spools: Arc<dyn SessionSpools>,
    /// Where blocking file work runs.
    pub blocking: BlockingPool,
    /// The project folder.
    pub project: ProjectWorkspace,
}

impl fmt::Debug for SessionPorts {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SessionPorts")
            .field("tools", &self.tools.native_descriptors().len())
            .field("project", &self.project)
            .finish_non_exhaustive()
    }
}
