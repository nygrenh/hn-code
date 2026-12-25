//! Pure master catalog domain: projects, the session index, devices, invites,
//! model-profile metadata, change feeds, and the [`MasterStore`] port.
//!
//! The crate performs no I/O and holds no secret: invite codes are only
//! compared through salted hashes, and provider keys stay in the key store
//! behind a [`CredentialRef`]. Persistence rows and protocol DTOs convert
//! explicitly at their owning boundaries.
//!
//! ```
//! use hn_code_catalog::{FeedCursor, FeedPosition, FeedResume, TombstoneFloor};
//!
//! # fn main() -> Result<(), hn_code_catalog::Error> {
//! let position = FeedPosition::new(TombstoneFloor::try_from(10_i64)?, FeedCursor::try_from(20_i64)?);
//! assert_eq!(position.resume(FeedCursor::try_from(9_i64)?), FeedResume::SnapshotRequired);
//! assert_eq!(position.resume(FeedCursor::try_from(10_i64)?), FeedResume::Changes);
//! # Ok(())
//! # }
//! ```
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    catalog_err {
        Invalid { field: &'static str },
        Conflict { entity: CatalogEntity, field: &'static str },
        IdempotencyConflict,
        NotFound { entity: CatalogEntity },
        PreconditionFailed { reason: Precondition },
        LimitExceeded { limit: CatalogLimit },
        DeviceRevoked,
        SessionUnavailable,
        IdentityMismatch,
        Busy,
        Database,
        Io,
        Corrupt { entity: CatalogEntity, detail: &'static str },
        SchemaMismatch,
        Misconfigured
    }
);

pub use actor::{Actor, ActorKey};
pub use attention::{
    ApprovalOutcome, AttentionChange, AttentionDetail, AttentionEntry, AttentionRecord,
    AttentionState, Resolutions, ResolvedApproval,
};
pub use device::{
    Device, DeviceKind, DeviceName, DeviceParts, DeviceStaticPub, LAST_SEEN_WRITE_INTERVAL,
    NewDevice, Revocation, RevokeOrigin,
};
pub use environment::{
    ActiveEnvironment, CaptureFailure, CapturePhase, CaptureState, CapturedFacts,
    EnvironmentConfig, EnvironmentInput, EnvironmentLabel, EnvironmentMessage, EnvironmentSummary,
    MAX_ENVIRONMENT_INPUT_BYTES, MAX_ENVIRONMENT_INPUTS, MAX_ENVIRONMENT_VARIABLES,
    ProjectEnvironment, ShellName, StalePolicy, VariableName,
};
pub use failure::{CatalogEntity, CatalogLimit, Precondition};
pub use feed::{
    CatalogChange, FeedChange, FeedPage, FeedPosition, FeedRead, FeedResume, TOMBSTONE_KEEP_AGE,
    TOMBSTONE_KEEP_NEWEST, Tombstone, TombstoneRetention, TombstoneTarget,
};
pub use idempotency::{
    CommandDigest, CommandKind, IDEMPOTENCY_RETENTION, IdempotencyClaim, IdempotencyCompletion,
    IdempotencyOutcome, IdempotencyRecord, IdempotencyRef, IdempotencyState, IdempotentWrite,
    PendingIdempotency, PendingResolution,
};
pub use invite::{
    INVITE_CODE_HASH_TAG, INVITE_MAX_ATTEMPTS, INVITE_MAX_OPEN, INVITE_MAX_TTL, INVITE_RETENTION,
    Invite, InviteAttempts, InviteCode, InviteCodeHash, InviteCodeSalt, InviteLabel, InviteParts,
    InviteRejection, InviteState, InviteStatus, InviteTtl, NewInvite, ensure_invite_capacity,
};
pub use master::{
    KeyStoreBackend, MasterDisplayName, MasterMetadata, MasterParts, NewMaster, Permission,
    SessionDefaults,
};
pub use profile::{
    BaseUrl, ContextWindow, ContextWindowTokens, CredentialRef, DataCollection, FallbackModels,
    FallbackPolicy, LatencyMillis, MAX_FALLBACK_MODELS, MAX_ROUTING_PROVIDERS, MaxOutputTokens,
    MaxPrice, ModelName, ModelProfile, ModelProfileParts, OpenRouterSettings, ParameterPolicy,
    ProfileListing, ProfileName, ProfileParams, ProfileUsage, ProviderKind, ProviderRouting,
    ProviderRoutingParts, ProviderSettings, ProviderSlug, Quantization, ReasoningBudgetTokens,
    ReasoningConfig, ReasoningEffort, ReasoningVisibility, RetentionPolicy, RoutingSort,
    SecretState, SortBy, SortPartition, TemperatureMilli, TokensPerSecond, WindowSource,
};
pub use project::{Project, ProjectName, RepoPath};
pub use query::{
    ArchivedFilter, Page, PageLimit, SessionFilter, SessionPageCursor, TitleSearchQuery,
};
pub use seq::{
    BootEpoch, ChangeSeq, FeedCursor, HeadSeq, Revision, SummaryVersion, TombstoneFloor,
};
pub use server::{FirstTokenSecs, ModelServer, ModelServerSettings, QueueOrder, RequestsAtOnce};
pub use session::{
    Archival, AvailabilityReason, DeleteRequest, IndexUpdate, IndexUpdateDrop, IndexUpdateOutcome,
    QueuedCount, SessionActivity, SessionAvailability, SessionErrorReason, SessionIndexEntry,
    SessionIndexParts, SessionLifecycle, SessionMode, SessionStatus, SessionSummary, SessionTitle,
    TitleSource,
};
pub use store::{
    AbortProfileCredentialReplacement, AddProfile, AdoptSession, ArchiveProject, ArchiveSession,
    BeginProfileCredentialReplacement, CancelInvite, ClearEnvironment, CreateSessionBegin,
    CreateSessionFinish, DeleteSessionBegin, DeleteSessionFinish, MasterProfileSelection,
    MasterStore, PublishProfileCredentialReplacement, RedeemInvite, RedeemOutcome, RegisterProject,
    RemoveProfile, RenameDevice, RetiredCredential, RevokeDevice, SaveEnvironment, SetModelServer,
    SetProfileCredential, TitleSearch, UnarchiveProject, UnarchiveSession, UpdateProfile,
    UpdateProject,
};

// Declared first so the generators are in textual scope for every other module.
#[macro_use]
mod macros;

mod actor;
mod attention;
mod device;
mod environment;
mod failure;
mod feed;
mod idempotency;
mod invite;
mod master;
mod profile;
mod project;
mod query;
mod seq;
mod server;
mod session;
mod store;

pub mod prelude;
pub mod re_exports;
