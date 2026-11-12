//! The ports master-runtime provides to an actor.
use crate::prelude::*;

use std::{fmt, sync::Arc};

use agent::{ModelProvider, ToolRegistry};
use base::BoxFuture;
use session::{
    ModelChoice, SessionStore,
    re_exports::{BlobRef, ProfileId},
};
use turn_engine::ContextBudget;
use work_queue::ResourceRequest;

pub use store_blobs::StoreBlobs;

mod store_blobs;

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

/// Master-level resources: `session-active`, `model(profile)`, `process`, `repo(project)`.
///
/// An open, object-safe port owned by master-runtime (S3-1 §2.2, §2.4).
///
/// # Deadlines and cancellation
///
/// `acquire` waits FIFO-fair without its own deadline; the actor bounds it by
/// `resource_wait_max` and drops it on Stop or shutdown. Dropping the future
/// before it resolves acquires nothing.
pub trait MasterResources: Send + Sync {
    /// Acquires one resource request.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Port`] when the resource cannot be granted at all, for example
    /// during master shutdown. Nothing is held after an error.
    fn acquire(&self, request: ResourceRequest) -> BoxFuture<'_, Result<ResourcePermit, Error>>;
}

/// A resolved model for one turn.
#[derive(Clone)]
pub struct ResolvedModel {
    /// What the claim records.
    pub choice: ModelChoice,
    /// The provider for the turn's rounds.
    pub provider: Arc<dyn ModelProvider>,
    /// The context budget of the profile.
    pub budget: ContextBudget,
    /// The system prompt for the turn's mode.
    pub system: Option<String>,
}

impl fmt::Debug for ResolvedModel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ResolvedModel")
            .field("choice", &self.choice)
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
}

/// Writes session blobs: long block text that does not fit an event (S3-1 §2.13).
///
/// An open, object-safe port; [`StoreBlobs`] adapts a `BlobStore`. The blob is durable
/// when the future resolves, before the referencing event commits.
pub trait SessionBlobs: Send + Sync {
    /// Stores `text` as a `text/plain` blob.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Blob`] on a storage failure or a broken bound. Dropping the future
    /// leaves at most an unreferenced blob.
    fn put_text(&self, text: String) -> BoxFuture<'_, Result<BlobRef, Error>>;
}

/// Everything an actor runs against. Adapters are composed by the binary.
#[derive(Clone)]
pub struct SessionPorts {
    /// Opens the session database.
    pub store: Arc<dyn SessionStore>,
    /// Master-level resources.
    pub resources: Arc<dyn MasterResources>,
    /// Profiles and providers.
    pub models: Arc<dyn ModelResolver>,
    /// Session blobs.
    pub blobs: Arc<dyn SessionBlobs>,
    /// The tools offered to the model; empty in P3.
    pub tools: Arc<dyn ToolRegistry>,
}

impl fmt::Debug for SessionPorts {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SessionPorts")
            .field("tools", &self.tools.descriptors().len())
            .finish_non_exhaustive()
    }
}
