//! Conversions between the closed work-queue codes and the open stored codes.
use crate::prelude::*;

use crate::{AutoHold, ChoiceEvidence, SummaryMethod, WithdrawnReason};
use event_records as records;
use work_queue::{
    Actor, Effect, Effects, FailureClass, InterruptReason, Mode, PlanStart, StateKind,
};

/// Defines the two directions between a closed type and its open stored code.
macro_rules! closed_code {
    ($to:ident, $from:ident, $closed:ident, $field:literal { $($variant:ident),+ $(,)? }) => {
        pub(crate) fn $to(value: $closed) -> records::$closed {
            match value {
                $( $closed::$variant => records::$closed::$variant, )+
            }
        }

        pub(crate) fn $from(value: records::$closed) -> Result<$closed, Error> {
            match value {
                $( records::$closed::$variant => Ok($closed::$variant), )+
                records::$closed::Unknown(_) => Err(session_err!(
                    InvalidEvent { field: $field },
                    concat!("unknown ", $field, " code")
                )),
            }
        }
    };
}

closed_code!(mode_to_record, mode_from_record, Mode, "mode" { Ask, Plan, Agent });
closed_code!(hold_to_record, hold_from_record, AutoHold, "auto_hold" { None, UntilFull });
closed_code!(start_to_record, start_from_record, PlanStart, "start" { Continue, Fresh });
closed_code!(method_to_record, method_from_record, SummaryMethod, "summary_method" {
    Whole, ToAnchor, Transcript,
});
closed_code!(evidence_to_record, evidence_from_record, ChoiceEvidence, "evidence" {
    Estimated, Refused,
});
closed_code!(withdrawn_to_record, withdrawn_from_record, WithdrawnReason, "withdrawn_reason" {
    MessageGone, ModelChanged, ConversationChanged, FitsNow,
});
closed_code!(effect_to_record, effect_from_record, Effect, "effect" {
    ReadWorkspace, WriteWorkspace, RunProcess, Network, External, Delegates,
});
closed_code!(effects_to_record, effects_from_record, Effects, "effects" { None, Possible });
closed_code!(reason_to_record, reason_from_record, InterruptReason, "interrupt_reason" {
    Crash, Shutdown,
});
closed_code!(class_to_record, class_from_record, FailureClass, "failure_class" {
    ProviderAuth, ProviderRateLimited, ProviderUnavailable, ProviderTimeout,
    ProviderInvalidResponse, ProviderInvalidRequest, ContextTooLarge, NoProfile,
    TurnBudgetExceeded, WorkspaceError, WorkspaceBusy, ResourceBusy, Internal, Rejected,
    ProviderBilling, ProviderModelUnavailable, OutputLimit, ContentFilter, SummaryFailed,
});

pub(crate) fn actor_to_record(actor: Actor) -> records::Actor {
    match actor {
        Actor::Master => records::Actor::Master,
        Actor::Device(device) => records::Actor::Device(device),
    }
}

pub(crate) fn actor_from_record(actor: records::Actor) -> Actor {
    match actor {
        records::Actor::Master => Actor::Master,
        records::Actor::Device(device) => Actor::Device(device),
    }
}

pub(crate) fn state_to_record(state: StateKind) -> records::ItemState {
    match state {
        StateKind::Queued => records::ItemState::Queued,
        StateKind::Running => records::ItemState::Running,
        StateKind::Stopping => records::ItemState::Stopping,
        StateKind::Succeeded => records::ItemState::Succeeded,
        StateKind::Failed => records::ItemState::Failed,
        StateKind::Stopped => records::ItemState::Stopped,
        StateKind::Interrupted => records::ItemState::Interrupted,
        StateKind::Cancelled => records::ItemState::Cancelled,
        StateKind::Delivered => records::ItemState::Delivered,
    }
}

pub(crate) fn queue_error(error: work_queue::Error) -> Error {
    let kind = error.kind();
    let message = error.message().to_owned();
    session_err!(Queue { kind }, message, error)
}

pub(crate) fn record_error(error: records::Error) -> Error {
    let kind = error.kind();
    if let records::ErrorKind::TooLarge { .. } | records::ErrorKind::TooLong { .. } = kind {
        return session_err!(
            LimitExceeded {
                limit: crate::SessionLimit::EventSize
            },
            "event exceeds its size bound",
            error
        );
    }
    let message = error.message().to_owned();
    session_err!(Record { kind }, message, error)
}
