//! Per-kind body structs, the kind registry and typed body dispatch.
use crate::prelude::*;

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::{
    check::{Check, CheckMode},
    encoded::map_decode_error,
    kind::{Criticality, KindInfo},
};

pub use context::{
    ContextRootCreated, ContextRootSelected, ContextSummaryFailed, ContextSummaryStarted,
    SummaryChoiceAsked, SummaryChoiceResolved,
};
pub use control::{Recovered, StopApplied, StopRequested};
pub use plan::{PlanDecided, PlanProposed};
pub use session::{ActiveBranchSet, AllowRuleAdded, PolicySet, SessionCreated, TitleSet};
pub use tool::{
    ApprovalRequested, ApprovalResolved, ToolCallCompleted, ToolCallRequested, ToolCallStarted,
};
pub use turn::{
    BlockAborted, BlockCompleted, BlockStarted, ModelCallCompleted, ModelCallStarted,
    RoundAdmissionClosed, SteerDelivered, TurnFinished, TurnStarted, UserMessage,
};
pub use workspace::{WorkspaceActionFinished, WorkspaceActionStarted};

/// Defines one frozen body struct (rule E1) ending with `ext` (rule E10).
///
/// Contract: field order is the encoding order and never changes once
/// shipped; every field type implements `Check`. The macro adds the `ext`
/// tail, the `Check` walk and, in tests, a max-size instance.
macro_rules! event_body {
    (
        $(#[$meta:meta])*
        $name:ident {
            $( $(#[$field_meta:meta])* $field:ident : $type:ty ),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Debug, Eq, PartialEq, ::serde::Serialize, ::serde::Deserialize)]
        pub struct $name {
            $( $(#[$field_meta])* pub $field: $type, )+
            /// Extension tail; v10 writers leave it empty.
            pub ext: $crate::ExtList,
        }

        impl $crate::check::Check for $name {
            fn check(&self, mode: $crate::check::CheckMode) -> Result<(), Error> {
                $( $crate::check::Check::check(&self.$field, mode)?; )+
                $crate::check::Check::check(&self.ext, mode)
            }
        }

        #[cfg(test)]
        impl $crate::tests::MaxInstance for $name {
            fn max_instance() -> Self {
                Self {
                    $( $field: $crate::tests::MaxInstance::max_instance(), )+
                    ext: $crate::ExtList::empty(),
                }
            }
        }
    };
}

/// Defines the kind registry, [`EventBody`] and the typed dispatch from one list.
///
/// Contract: each entry is `Struct = CONST, code, Criticality;`. Codes are
/// append-only and never reused; the criticality of a code is frozen.
macro_rules! event_registry {
    ($( $name:ident = $constant:ident, $code:literal, $criticality:ident; )+) => {
        impl EventKind {
            $(
                #[doc = concat!("Kind of [`", stringify!($name), "`].")]
                pub const $constant: Self = Self::from_code($code);
            )+
        }

        /// Every known kind in code order.
        pub(crate) const REGISTRY: &[KindInfo] = &[$(
            KindInfo {
                kind: EventKind::$constant,
                name: stringify!($name),
                criticality: Criticality::$criticality,
            },
        )+];

        /// A typed event body, or the preserved bytes of an unknown kind.
        #[derive(Clone, Debug, Eq, PartialEq)]
        pub enum EventBody {
            $(
                #[doc = concat!("Body of [`EventKind::", stringify!($constant), "`].")]
                $name(Box<$name>),
            )+
            /// A kind this build does not know; kept verbatim.
            Unknown(UnknownBody),
        }

        $(
            impl From<$name> for EventBody {
                fn from(body: $name) -> Self {
                    Self::$name(Box::new(body))
                }
            }

            impl sealed::Sealed for $name {}

            impl KindBody for $name {
                const KIND: EventKind = EventKind::$constant;
            }
        )+

        impl EventBody {
            /// The body's kind.
            pub fn kind(&self) -> EventKind {
                match self {
                    $( Self::$name(_) => EventKind::$constant, )+
                    Self::Unknown(body) => body.kind,
                }
            }

            pub(crate) fn decode(
                class: KindClass,
                kind: EventKind,
                flags: EventFlags,
                bytes: &[u8],
            ) -> Result<Self, Error> {
                if let KindClass::Unknown { .. } = class {
                    return Ok(Self::Unknown(UnknownBody { kind, flags, bytes: bytes.to_vec() }));
                }
                match kind {
                    $( EventKind::$constant => decode_checked::<$name>(bytes).map(Self::from), )+
                    _ => Ok(Self::Unknown(UnknownBody { kind, flags, bytes: bytes.to_vec() })),
                }
            }

            pub(crate) fn encode_for_write(&self) -> Result<(EventKind, Vec<u8>), Error> {
                match self {
                    $( Self::$name(body) => Ok((EventKind::$constant, encode_checked(body.as_ref())?)), )+
                    Self::Unknown(body) => Err(records_err!(
                        UnregisteredKind { kind: body.kind.code() },
                        "only registered kinds can be written"
                    )),
                }
            }
        }
    };
}

mod context;
mod control;
mod plan;
mod session;
mod tool;
mod turn;
mod workspace;

event_registry! {
    SessionCreated = SESSION_CREATED, 0x0001, Critical;
    TitleSet = TITLE_SET, 0x0002, NonCritical;
    PolicySet = POLICY_SET, 0x0003, Critical;
    AllowRuleAdded = ALLOW_RULE_ADDED, 0x0004, NonCritical;
    ActiveBranchSet = ACTIVE_BRANCH_SET, 0x0005, Critical;
    TurnStarted = TURN_STARTED, 0x0100, Critical;
    UserMessage = USER_MESSAGE, 0x0101, NonCritical;
    SteerDelivered = STEER_DELIVERED, 0x0102, NonCritical;
    TurnFinished = TURN_FINISHED, 0x0103, Critical;
    ModelCallStarted = MODEL_CALL_STARTED, 0x0110, NonCritical;
    ModelCallCompleted = MODEL_CALL_COMPLETED, 0x0111, NonCritical;
    RoundAdmissionClosed = ROUND_ADMISSION_CLOSED, 0x0112, NonCritical;
    BlockStarted = BLOCK_STARTED, 0x0120, NonCritical;
    BlockCompleted = BLOCK_COMPLETED, 0x0121, NonCritical;
    BlockAborted = BLOCK_ABORTED, 0x0122, NonCritical;
    ToolCallRequested = TOOL_CALL_REQUESTED, 0x0200, NonCritical;
    ToolCallStarted = TOOL_CALL_STARTED, 0x0201, NonCritical;
    ToolCallCompleted = TOOL_CALL_COMPLETED, 0x0202, NonCritical;
    ApprovalRequested = APPROVAL_REQUESTED, 0x0210, NonCritical;
    ApprovalResolved = APPROVAL_RESOLVED, 0x0211, NonCritical;
    WorkspaceActionStarted = WORKSPACE_ACTION_STARTED, 0x0301, NonCritical;
    WorkspaceActionFinished = WORKSPACE_ACTION_FINISHED, 0x0302, NonCritical;
    StopRequested = STOP_REQUESTED, 0x0400, NonCritical;
    StopApplied = STOP_APPLIED, 0x0401, NonCritical;
    Recovered = RECOVERED, 0x0402, NonCritical;
    ContextSummaryStarted = CONTEXT_SUMMARY_STARTED, 0x0500, NonCritical;
    ContextSummaryFailed = CONTEXT_SUMMARY_FAILED, 0x0501, NonCritical;
    ContextRootCreated = CONTEXT_ROOT_CREATED, 0x0502, Critical;
    ContextRootSelected = CONTEXT_ROOT_SELECTED, 0x0503, Critical;
    SummaryChoiceAsked = SUMMARY_CHOICE_ASKED, 0x0504, NonCritical;
    SummaryChoiceResolved = SUMMARY_CHOICE_RESOLVED, 0x0505, NonCritical;
    PlanProposed = PLAN_PROPOSED, 0x0600, NonCritical;
    PlanDecided = PLAN_DECIDED, 0x0601, NonCritical;
}

/// A body type of one registered kind. Sealed: only this crate defines kinds.
pub trait KindBody: sealed::Sealed {
    /// The body's kind number.
    const KIND: EventKind;
}

/// The preserved body of a kind this build does not know.
#[derive(Clone, Eq, PartialEq)]
pub struct UnknownBody {
    kind: EventKind,
    flags: EventFlags,
    bytes: Vec<u8>,
}

impl UnknownBody {
    /// The unknown kind number.
    pub const fn kind(&self) -> EventKind {
        self.kind
    }

    /// The record's flags.
    pub const fn flags(&self) -> EventFlags {
        self.flags
    }

    /// The opaque body bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Criticality a reader must honour for this body.
    pub fn criticality(&self) -> Criticality {
        if self.flags.is_critical() || self.flags.has_reserved_bits() {
            Criticality::Critical
        } else {
            Criticality::NonCritical
        }
    }
}

impl fmt::Debug for UnknownBody {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UnknownBody")
            .field("kind", &self.kind)
            .field("flags", &self.flags)
            .field("len", &self.bytes.len())
            .finish()
    }
}

mod sealed {
    pub trait Sealed {}
}

fn decode_checked<'a, T>(bytes: &'a [u8]) -> Result<T, Error>
where
    T: Deserialize<'a> + Serialize + Check,
{
    let body: T = serde_base::decode_strict(bytes).map_err(map_decode_error)?;
    body.check(CheckMode::Read)?;
    Ok(body)
}

fn encode_checked<T>(body: &T) -> Result<Vec<u8>, Error>
where
    T: Serialize + Check,
{
    body.check(CheckMode::Write)?;
    serde_base::encode(body).map_err(|error| records_err!(Encode, "failed to encode body", error))
}
