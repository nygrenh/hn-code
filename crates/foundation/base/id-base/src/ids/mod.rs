//! The UUID identifier types.
use crate::prelude::*;

uuid_id!(
    /// Identifies a durable tool-approval request.
    ApprovalId
);
uuid_id!(
    /// Identifies one attempt at running a work item.
    AttemptId
);
uuid_id!(
    /// Identifies a streamed content block within a turn.
    BlockId
);
uuid_id!(
    /// Identifies a context root: where a branch's requests start reading.
    ContextRootId
);
uuid_id!(
    /// Identifies a durable event record.
    EventId
);
uuid_id!(
    /// Client-chosen key (UUIDv4) that makes a mutating request idempotent.
    IdempotencyKey
);
uuid_id!(
    /// Identifies a single-use pairing invite.
    InviteId
);
uuid_id!(
    /// Identifies a work item in a session queue.
    ItemId
);
uuid_id!(
    /// Identifies a user or assistant message.
    MessageId
);
uuid_id!(
    /// Identifies a plan the model proposed.
    PlanId
);
uuid_id!(
    /// Identifies a model profile.
    ProfileId
);
uuid_id!(
    /// Identifies a project.
    ProjectId
);
uuid_id!(
    /// Identifies a tool allow-rule.
    RuleId
);
uuid_id!(
    /// Identifies a session.
    SessionId
);
uuid_id!(
    /// Identifies a question about which model writes a context summary.
    SummaryChoiceId
);
uuid_id!(
    /// Identifies one run that writes a context summary.
    SummaryId
);
uuid_id!(
    /// Identifies a tool call proposed by the model.
    ToolCallId
);
uuid_id!(
    /// Identifies a turn in a session's turn tree.
    TurnId
);
uuid_id!(
    /// Identifies a staged blob upload.
    UploadId
);
