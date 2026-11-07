//! View types: the only surface user interfaces build on.
//!
//! Nothing here names a protocol DTO. Enums that grow with the protocol are
//! non-exhaustive so tool rows, approvals, queue lanes and branches can be added
//! without reshaping them. Snapshots are cheap to clone: turns are shared by
//! `Arc` and a change clones only the turn it touches.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module only composes view types"
)]
use crate::prelude::*;

use id_base::MasterId;

pub use catalog::{
    BlobChunkView, MasterInfoView, ProfileParams, ProfileView, ProjectView, SessionDetailView,
    SessionListView, SessionRow, StopAcceptedView, StopTargetView, ToolView, WorkItemView,
};
pub use codes::{
    BlockAbortReason, BlockKind, DeviceKind, Effects, FailureClass, InterruptReason, ItemKind,
    ItemState, LaneKind, Mode, NotFoundEntity, ReasoningLevel, RpcCode, SessionStatus, TitleSource,
    ToolEffect, TurnOrigin, TurnOutcome, TurnPhase,
};
pub use connection::{
    ConnectionView, DeviceView, MasterPhase, MasterSpec, PairingSecret, PairingTicket,
};
pub use event::{ClientEvent, IntegrityFailure, IntegrityFault, ProtocolViolation, SessionChange};
pub use intent::{
    Delivery, DeltaPreference, FollowMode, IncludeArchived, Intent, IntentFailure, IntentId,
    IntentReply, IntentStatus, Mutation, OutboxRow, OutboxState, PageCursor, PreconditionView,
    ReadRequest, Replayed, RpcFailure, RpcFailureDetail, SecretBytes, SessionPolicyChoice,
    StopRequest, TurnOverrides,
};
pub use session::{
    Actor, AttachmentView, BlobRefView, BlockState, BlockView, ContentView, KeptRecordView,
    MessageOrigin, OpenBlock, ProjectionState, SessionView, StreamState, SyncState,
    TranscriptEntry, TurnFinish, TurnState, TurnView, UsageView, UserMessageView,
};

mod catalog;
mod codes;
mod connection;
mod event;
mod intent;
mod session;

/// A master-qualified id: ids are unique per master only (D7.1).
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Q<T> {
    master: MasterId,
    id: T,
}

impl<T> Q<T> {
    /// Qualifies `id` with its master.
    pub const fn new(master: MasterId, id: T) -> Self {
        Self { master, id }
    }

    /// The owning master.
    pub const fn master(&self) -> MasterId {
        self.master
    }

    /// The master-local id.
    pub const fn id(&self) -> &T {
        &self.id
    }
}
