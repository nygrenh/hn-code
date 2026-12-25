//! The master runtime (S3-1 §2.1-§2.2, §2.11-§2.14, §5): startup reconcile, the session
//! supervisor, the catalog writer and its attention feed, approvals, projects, profiles,
//! pairing and master resources.
//!
//! [`DataDir::open`] validates and locks the data directory. The binary then opens its
//! adapters at the paths it names and passes them as [`MasterPorts`] to
//! [`MasterRuntime::start`], which checks the identity, reconciles the catalog against
//! `sessions/*` and starts the catalog actor and the supervisor. Every command of
//! [`MasterRuntime`] takes domain types and an [`Actor`](catalog::Actor) set by the caller
//! from the connection, never from a request body. [`MasterRuntime::shutdown`] drains every
//! actor and joins every task.
//!
//! Error kinds: `Invalid` (a rejected value), `InsecurePermissions`, `DataDirLocked`,
//! `IdentityMismatch`, `RepositoryPath` (why a folder cannot be a project), `SessionUnavailable`, `Busy`, `ShuttingDown`,
//! `Timeout` (`store_op_deadline`), `Io`, `Entropy`, `Catalog` (a catalog rule or store
//! kind), `StaleRevision` (a project edit against an older revision; carries the current
//! one), `Session` (a session actor kind), `SessionStore`, `KeyStore`, `Provider`
//! (a provider factory failure), `Environment` (why a captured environment cannot be
//! used), `Scratch` (why a scratch path cannot be read), `ModelCatalogUnavailable` (no model catalogue for a
//! provider kind) and `Internal`.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    master_runtime_err {
        Invalid { field: &'static str },
        InsecurePermissions,
        DataDirLocked,
        IdentityMismatch,
        RepositoryPath { problem: RepoPathProblem },
        SessionUnavailable,
        Busy,
        ShuttingDown,
        Timeout,
        Io,
        Entropy,
        Catalog { kind: catalog::ErrorKind },
        StaleRevision { current: catalog::Revision },
        Session { kind: session_runtime::ErrorKind },
        SessionStore { kind: session::ErrorKind },
        KeyStore { kind: key_store::ErrorKind },
        MissingActiveSecret,
        Provider,
        Environment { problem: exec::EnvironmentProblem },
        Scratch { problem: ScratchProblem },
        ModelCatalogUnavailable,
        Internal
    }
);

pub use attention::{AttentionItem, AttentionKind};
pub use catalogue::{
    CatalogFreshness, CatalogGeneration, MAX_MODEL_SEARCH_BYTES, ModelCatalogs, ModelPage,
    ModelPageCursor, ModelQuery, ModelSearch, PageContinuation, RefreshPolicy,
};
pub use commands::{
    AddProfile, CommandOutcome, CreateInvite, CreateSession, InviteCreated, PairOutcome,
    PairRequest, RegisterProject, UpdateProfile, UpdateProject,
};
pub use config::{RuntimeCapacities, RuntimeConfig, RuntimeConfigParts};
pub use data_dir::DataDir;
pub use environments::{
    ActivateEnvironment, CaptureEnvironment, ConfigureEnvironment, EnvironmentStatus,
    EnvironmentView,
};
pub use feeds::FeedWatch;
pub use models::{LocalModelsReport, LocalModelsStatus};
pub use pairing::LocalRevocation;
pub use ports::{
    MasterPorts, ModelProviderFactory, OperationIndex, SessionBlobsFactory, SessionSpoolsFactory,
    StoreBlobsFactory,
};
pub use projects::{RepoPathProblem, expand_home};
pub use runtime::{
    ApprovalListing, ArgsRead, ListedApproval, MasterRuntime, OfferedTool, ScratchPart,
    ScratchProblem, ScratchRange, SessionQueueFeed, SessionReadout, SessionSubscription,
    SummaryChoiceReadout, SummaryCost, WriterReadout, WriterReadouts,
};

mod attention;
mod catalog_actor;
mod catalogue;
mod commands;
mod config;
mod convert;
mod create;
mod data_dir;
mod defaults;
mod delete;
mod digest;
mod environments;
mod error;
mod feeds;
mod ids;
mod janitor;
mod model_queue;
mod models;
mod open_files;
mod pairing;
mod ports;
mod profiles;
mod projects;
mod readers;
mod resources;
mod runtime;
mod shared;
mod shared_line;
mod startup;
mod supervisor;

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests;
