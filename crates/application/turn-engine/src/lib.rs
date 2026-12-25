//! The turn round loop over the provider, tool registry and actor-commit ports.
//!
//! [`run_turn`] drives one claimed turn to an [`Outcome`]: provider rounds, then
//! tool rounds decided by session policy and dispatched only through the registry.
//! It writes nothing itself: durable facts go through [`TurnPort::commit`], which
//! acks only after the actor committed them, approvals through
//! [`TurnPort::await_approval`], and ephemeral deltas through [`TurnPort::delta`].
//! [`assemble`] is the pure context selection over a `ContextView`, and it
//! measures how full the model's window is. [`measure_next`] does that alone, over
//! [`ContextReads`], so also between turns. [`plan_summary`] and [`SummaryDraft::write`] have the
//! model write the summary that a later request starts from.
//!
//! Error kinds: `InvalidConfig` (a rejected [`TurnConfigParts`] value), `Port` (the
//! actor could not commit or read), `WorkspaceBusy` and `ResourceBusy` (a resource
//! wait expired behind the port), `EnvironmentChanged` (the project got another command
//! environment while a call waited), `Agent` (a provider or tool port error, with its
//! kind), `CorruptView` (a stored value the context cannot use), `Entropy`.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    turn_engine_err {
        InvalidConfig { field: &'static str },
        Port,
        WorkspaceBusy,
        ResourceBusy,
        EnvironmentChanged,
        Agent { kind: agent::ErrorKind },
        CorruptView { field: &'static str },
        Entropy
    }
);

pub use config::{TurnConfig, TurnConfigParts};
pub use context::{
    ASSUMED_BYTES_PER_TOKEN, AssembledContext, BlobTexts, ContextBudget, ContextInput,
    ContextUsage, ContextWindow, CutOff, KeepSteps, MeasuredContext, ParentEnd, RequestModel,
    RequestSetup, SummaryHold, TokenBasis, TokenEstimate, UNKNOWN_WINDOW_INPUT, UsageLevel,
    UsageParts, UsageSample, WindowSource, assemble, measure, measure_next,
};
pub use convert::{
    effect_from_agent, effect_set_to_record, effect_to_agent, sub_call_status, usage_to_record,
};
pub use engine::{OpeningSummary, OtherWriter, TurnPorts, TurnSpec, run_turn, script_prompt};
pub use failure::{Disposition, disposition};
pub use outcome::{Outcome, PartialBlock, TurnFailure, TurnReport};
pub use port::{
    ApprovalCancel, ApprovalVerdict, ContextReads, EnvironmentAnswer, MAX_DELTA_BYTES,
    ScriptResources, ScriptSeal, SummaryStart, TurnDelta, TurnFact, TurnPhase, TurnPort,
};
pub use summary::{
    SummaryDraft, SummaryError, SummaryForecast, SummaryOrder, SummaryPlan, SummaryReader,
    SummaryText, plan_summary,
};

mod chunk;
mod config;
mod context;
mod convert;
mod engine;
mod error;
mod failure;
mod outcome;
mod port;
mod summary;

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests;
