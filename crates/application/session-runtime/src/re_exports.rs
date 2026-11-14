//! Explicit boundary exports: the upstream types in this crate's public signatures.

pub use agent::{ModelProvider, ToolRegistry};
pub use base::BoxFuture;
pub use blobs::BlobStore;
pub use exec::{CommandExecutor, OutputSpool, OutputStream, SpooledOutput};
pub use runtime_base::{BlockingPool, CancellationToken};
pub use session::{
    ApprovalDecision, ApprovalRecord, ModelChoice, SessionKey, SessionStatus, SessionStore,
    SessionSummary, TurnEnd,
    re_exports::{
        ApprovalId, ApprovalOutcome, BlobRef, BlockId, BlockKind, EncodedRecord, EventHash,
        EventSeq, IdempotencyKey, ItemId, MediaType, ProfileId, ProjectId, SessionId, ToolCallId,
        TurnId,
    },
};
pub use turn_engine::{ContextBudget, TurnConfig, TurnPhase};
pub use work_queue::{
    Actor, EnqueueCommand, QueueLimits, ResourceRequest, StateKind, StopScope, Title, WorkItem,
};
pub use worktree::{BranchName, FileLimits, RepositoryPath, Workspace, WorktreePath};
