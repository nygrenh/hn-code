//! Typed domain events and their explicit conversions (S3-3 §4.4).
use crate::prelude::*;

use event_records::{self as records, EventBody, EventKind, ExtList};
use id_base::{ItemId, TurnId};

use crate::PlanDecision;

pub use choice::{SummaryChoiceAsked, SummaryChoiceResolved};
pub use context::{ContextRootCreated, ContextRootSelected, SummaryRun};
pub use control::{Recovered, StopApplied, StopRequested};
pub use plan::{PlanDecided, PlanProposed};
pub use session::{
    ActiveBranchSet, AllowRuleAdded, PolicySet, SessionCreated, TitleSet, TitleSource,
};
pub use summary::{ContextSummaryFailed, ContextSummaryStarted};
pub use tool::{
    ApprovalRequested, ApprovalResolution, ApprovalResolved, ToolCallCompleted, ToolCallRequested,
    ToolCallStarted,
};
pub use turn::{
    BlockAborted, BlockCompleted, BlockStarted, ModelCallCompleted, ModelCallStarted,
    RoundAdmissionClosed, SteerDelivered, TurnEnd, TurnFinished, TurnLineage, TurnStarted,
    UserMessage,
};
pub use workspace::{WorkspaceActionEnd, WorkspaceActionFinished, WorkspaceActionStarted};

/// Defines a domain event whose fields equal its body's, and both conversions.
///
/// Contract: the field names and types match the `hn-code-event-records` struct of the
/// same name. Conversions to a body leave `ext` empty (rule E10). `Debug` is separate.
macro_rules! mirror_event {
    (
        $(#[$meta:meta])*
        $name:ident {
            $( $(#[$field_meta:meta])* $field:ident : $type:ty ),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Eq, PartialEq)]
        pub struct $name {
            $( $(#[$field_meta])* pub $field: $type, )+
        }

        impl TryFrom<event_records::$name> for $name {
            type Error = Error;

            fn try_from(body: event_records::$name) -> Result<Self, Error> {
                Ok(Self { $( $field: body.$field, )+ })
            }
        }

        impl TryFrom<$name> for event_records::$name {
            type Error = Error;

            fn try_from(event: $name) -> Result<Self, Error> {
                Ok(Self {
                    $( $field: event.$field, )+
                    ext: event_records::ExtList::empty(),
                })
            }
        }
    };
}

mod choice;
mod context;
mod control;
mod plan;
mod session;
mod summary;
mod tool;
mod turn;
mod workspace;

/// Defines [`SessionEvent`] and its dispatch from one list.
macro_rules! session_events {
    ($( $name:ident ),+ $(,)?) => {
        /// A decoded, semantically typed event of one registered kind.
        #[derive(Clone, Debug, Eq, PartialEq)]
        pub enum SessionEvent {
            $(
                #[doc = concat!("See [`", stringify!($name), "`].")]
                $name(Box<$name>),
            )+
        }

        $(
            impl From<$name> for SessionEvent {
                fn from(event: $name) -> Self {
                    Self::$name(Box::new(event))
                }
            }
        )+

        impl TryFrom<EventBody> for SessionEvent {
            type Error = Error;

            /// Converts a typed body.
            ///
            /// # Errors
            ///
            /// [`ErrorKind::InvalidEvent`] for fields that break the kind's
            /// cross-field rules or hold an unknown closed code, and for an
            /// unknown kind.
            fn try_from(body: EventBody) -> Result<Self, Error> {
                match body {
                    $( EventBody::$name(body) => $name::try_from(*body).map(Self::from), )+
                    EventBody::Unknown(_) => Err(session_err!(
                        InvalidEvent { field: "kind" },
                        "unknown event kind"
                    )),
                }
            }
        }

        impl TryFrom<SessionEvent> for EventBody {
            type Error = Error;

            /// Converts to a typed body with an empty `ext`.
            ///
            /// # Errors
            ///
            /// [`ErrorKind::LimitExceeded`] when a list exceeds its body bound.
            fn try_from(event: SessionEvent) -> Result<Self, Error> {
                match event {
                    $( SessionEvent::$name(event) => {
                        records::$name::try_from(*event).map(EventBody::from)
                    } )+
                }
            }
        }

        impl SessionEvent {
            /// Returns the event's kind.
            pub fn kind(&self) -> EventKind {
                use records::KindBody as _;
                match self {
                    $( Self::$name(_) => records::$name::KIND, )+
                }
            }
        }
    };
}

session_events!(
    SessionCreated,
    TitleSet,
    PolicySet,
    AllowRuleAdded,
    ActiveBranchSet,
    TurnStarted,
    UserMessage,
    SteerDelivered,
    TurnFinished,
    ModelCallStarted,
    ModelCallCompleted,
    RoundAdmissionClosed,
    BlockStarted,
    BlockCompleted,
    BlockAborted,
    ToolCallRequested,
    ToolCallStarted,
    ToolCallCompleted,
    ApprovalRequested,
    ApprovalResolved,
    WorkspaceActionStarted,
    WorkspaceActionFinished,
    StopRequested,
    StopApplied,
    Recovered,
    ContextSummaryStarted,
    ContextSummaryFailed,
    ContextRootCreated,
    ContextRootSelected,
    SummaryChoiceAsked,
    SummaryChoiceResolved,
    PlanProposed,
    PlanDecided,
);

impl SessionEvent {
    /// Returns the turn stored in the indexed `events.turn_id` column.
    pub fn turn_id(&self) -> Option<TurnId> {
        match self {
            Self::TurnStarted(event) => Some(event.turn_id),
            Self::UserMessage(event) => Some(event.turn_id),
            Self::SteerDelivered(event) => Some(event.turn_id),
            Self::TurnFinished(event) => Some(event.turn_id),
            Self::ModelCallStarted(event) => Some(event.turn_id),
            Self::ModelCallCompleted(event) => Some(event.turn_id),
            Self::RoundAdmissionClosed(event) => Some(event.turn_id),
            Self::BlockStarted(event) => Some(event.turn_id),
            Self::BlockCompleted(event) => Some(event.turn_id),
            Self::BlockAborted(event) => Some(event.turn_id),
            Self::ToolCallRequested(event) => Some(event.turn_id),
            Self::ToolCallStarted(event) => Some(event.turn_id),
            Self::ToolCallCompleted(event) => Some(event.turn_id),
            Self::ApprovalRequested(event) => Some(event.turn_id),
            Self::ApprovalResolved(event) => Some(event.turn_id),
            Self::ContextSummaryStarted(event) => Some(event.place.turn()),
            Self::ContextRootCreated(event) => Some(event.root.head.place.turn()),
            Self::ContextRootSelected(event) => Some(event.turn_id),
            Self::SummaryChoiceAsked(event) => Some(event.question.leaf),
            Self::PlanProposed(event) => Some(event.turn_id),
            Self::PlanDecided(event) => Some(event.leaf_turn_id),
            _ => None,
        }
    }

    /// Returns the work item the event names as its owner, if any.
    pub fn item_id(&self) -> Option<ItemId> {
        match self {
            Self::TitleSet(event) => event.item_id,
            Self::PolicySet(event) => event.item_id,
            Self::ActiveBranchSet(event) => event.item_id,
            Self::TurnStarted(event) => Some(event.item_id),
            Self::SteerDelivered(event) => Some(event.item_id),
            Self::WorkspaceActionStarted(event) => Some(event.item_id),
            Self::WorkspaceActionFinished(event) => Some(event.item_id),
            Self::StopRequested(event) => Some(event.stop_item_id),
            Self::StopApplied(event) => Some(event.item_id),
            Self::ContextSummaryStarted(event) => Some(event.item_id),
            Self::ContextRootSelected(event) => Some(event.item_id),
            Self::SummaryChoiceAsked(event) => Some(event.item_id),
            Self::PlanDecided(event) => match event.decision {
                PlanDecision::Accepted { item, .. } => Some(item),
                PlanDecision::Rejected => None,
            },
            _ => None,
        }
    }
}

pub(crate) fn empty_ext() -> ExtList {
    ExtList::empty()
}
