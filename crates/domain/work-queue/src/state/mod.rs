//! The item state machine (S3-1 §2.4). Uncertainty is `Interrupted{Possible}`.
use crate::prelude::*;

use id_base::{ItemId, TurnId};

pub use failure::{FailureClass, FailureMessage};

mod failure;

text_enum!(
    /// Item states without their outcome data.
    StateKind, "state" {
        /// Waiting in its lane.
        Queued = "queued",
        /// Claimed and executing.
        Running = "running",
        /// Executing with a stop requested.
        Stopping = "stopping",
        /// Finished normally.
        Succeeded = "succeeded",
        /// Finished with a failure class.
        Failed = "failed",
        /// Ended by a Stop.
        Stopped = "stopped",
        /// Ended by a crash or shutdown.
        Interrupted = "interrupted",
        /// Removed from the queue before it ran.
        Cancelled = "cancelled",
        /// A steer item absorbed by a running turn.
        Delivered = "delivered",
    }
);

text_enum!(
    /// Whether an interrupted item may have had external effects.
    Effects, "interrupted_effects" {
        /// No effect had started.
        None = "none",
        /// An effect started and has no recorded end.
        Possible = "possible",
    }
);

text_enum!(
    /// Why an item was interrupted.
    InterruptReason, "interrupt_reason" {
        /// The master or actor died.
        Crash = "crash",
        /// A graceful shutdown's drain deadline expired.
        Shutdown = "shutdown",
    }
);

text_enum!(
    /// The transitions without their data.
    TransitionKind, "transition" {
        /// Queued to Running.
        Claim = "claim",
        /// Queued to Delivered.
        Deliver = "deliver",
        /// Queued to Cancelled.
        Cancel = "cancel",
        /// Running to Stopping.
        RequestStop = "request_stop",
        /// Running or Stopping to Succeeded.
        Succeed = "succeed",
        /// Running or Stopping to Failed.
        Fail = "fail",
        /// Stopping to Stopped.
        Stop = "stop",
        /// Running or Stopping to Interrupted.
        Interrupt = "interrupt",
    }
);

/// Who ended an item, and through which Stop record. A passive record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EndedBy {
    /// The actor.
    pub actor: Actor,
    /// The Stop row, when a Stop ended the item.
    pub stop_item: Option<ItemId>,
}

/// An item's state with its outcome data.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ItemState {
    /// Waiting in its lane.
    Queued,
    /// Claimed and executing.
    Running,
    /// Executing with a stop requested.
    Stopping,
    /// Finished normally.
    Succeeded,
    /// Finished with a failure.
    Failed {
        /// The failure class.
        class: FailureClass,
        /// A safe human message.
        message: Option<FailureMessage>,
    },
    /// Ended by a Stop.
    Stopped {
        /// Who stopped it.
        by: EndedBy,
    },
    /// Ended by a crash or shutdown.
    Interrupted {
        /// Whether effects may have happened.
        effects: Effects,
        /// Why it was interrupted.
        reason: InterruptReason,
    },
    /// Removed from the queue before it ran.
    Cancelled {
        /// Who cancelled it.
        by: EndedBy,
    },
    /// Absorbed by a running turn.
    Delivered {
        /// The turn that received it.
        turn: TurnId,
    },
}

/// A requested state change.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Transition {
    /// Starts the item.
    Claim,
    /// Delivers a steer item to `turn`.
    Deliver {
        /// The running turn.
        turn: TurnId,
    },
    /// Cancels a queued item.
    Cancel {
        /// Who cancelled it.
        by: EndedBy,
    },
    /// Requests a stop of a running item.
    RequestStop,
    /// Finishes normally.
    Succeed,
    /// Finishes with a failure.
    Fail {
        /// The failure class.
        class: FailureClass,
        /// A safe human message.
        message: Option<FailureMessage>,
    },
    /// Finishes a stopping item as stopped.
    Stop {
        /// Who stopped it.
        by: EndedBy,
    },
    /// Records a crash or shutdown; only recovery produces this.
    Interrupt {
        /// Whether effects may have happened.
        effects: Effects,
        /// Why it was interrupted.
        reason: InterruptReason,
    },
}

impl Transition {
    /// Returns the transition without its data.
    pub fn kind(&self) -> TransitionKind {
        match self {
            Self::Claim => TransitionKind::Claim,
            Self::Deliver { .. } => TransitionKind::Deliver,
            Self::Cancel { .. } => TransitionKind::Cancel,
            Self::RequestStop => TransitionKind::RequestStop,
            Self::Succeed => TransitionKind::Succeed,
            Self::Fail { .. } => TransitionKind::Fail,
            Self::Stop { .. } => TransitionKind::Stop,
            Self::Interrupt { .. } => TransitionKind::Interrupt,
        }
    }
}

impl ItemState {
    /// Returns the state without its data.
    pub fn kind(&self) -> StateKind {
        match self {
            Self::Queued => StateKind::Queued,
            Self::Running => StateKind::Running,
            Self::Stopping => StateKind::Stopping,
            Self::Succeeded => StateKind::Succeeded,
            Self::Failed { .. } => StateKind::Failed,
            Self::Stopped { .. } => StateKind::Stopped,
            Self::Interrupted { .. } => StateKind::Interrupted,
            Self::Cancelled { .. } => StateKind::Cancelled,
            Self::Delivered { .. } => StateKind::Delivered,
        }
    }

    /// Returns `true` once no further transition exists.
    pub fn is_terminal(&self) -> bool {
        !matches!(self, Self::Queued | Self::Running | Self::Stopping)
    }

    /// Returns `true` while the item occupies its lane.
    pub fn is_executing(&self) -> bool {
        matches!(self, Self::Running | Self::Stopping)
    }

    /// Returns `true` for the states a retry accepts.
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::Failed { .. } | Self::Interrupted { .. } | Self::Stopped { .. }
        )
    }

    /// Returns the state `transition` leads to.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidTransition`] for an illegal pair. The state is unchanged.
    pub fn apply(&self, transition: &Transition) -> Result<Self, Error> {
        match (self, transition) {
            (Self::Queued, Transition::Claim) => Ok(Self::Running),
            (Self::Queued, Transition::Cancel { by }) => Ok(Self::Cancelled { by: *by }),
            (Self::Queued, Transition::Deliver { turn }) => Ok(Self::Delivered { turn: *turn }),
            (Self::Running, Transition::RequestStop) => Ok(Self::Stopping),
            (Self::Stopping, Transition::Stop { by }) => Ok(Self::Stopped { by: *by }),
            (Self::Running | Self::Stopping, Transition::Succeed) => Ok(Self::Succeeded),
            (Self::Running | Self::Stopping, Transition::Fail { class, message }) => {
                Ok(Self::Failed {
                    class: *class,
                    message: message.clone(),
                })
            }
            (Self::Running | Self::Stopping, Transition::Interrupt { effects, reason }) => {
                Ok(Self::Interrupted {
                    effects: *effects,
                    reason: *reason,
                })
            }
            _ => Err(illegal(self.kind(), transition.kind())),
        }
    }
}

pub(crate) fn illegal(from: StateKind, transition: TransitionKind) -> Error {
    work_queue_err!(
        InvalidTransition { from, transition },
        format!("illegal transition {transition} from {from}")
    )
}
