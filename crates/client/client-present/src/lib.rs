//! Shared human-readable wording and formatters for client views.
#![forbid(unsafe_code)]
#![deny(clippy::use_debug)]

pub use chat::{
    ApprovalAnswer, ToolKind, approval_answer, approval_question, composer_hint, mode_picker,
    model_picker, session_model, thinking, tool_change, tool_kind, tool_result, tool_subject,
    tool_verb, working,
};
pub use close::{CloseLead, UNSAVED_ROW, Unsaved, unsaved_changes};
pub use ending::{Ending, effects, failure_class, provider_quote, turn_ending, turn_outcome};
pub use event::{client_event, notification};
pub use failure::{failure, intent_status};
pub use folder::folder_problem;
pub use format::{absolute, ago, bytes, chars, duration, expires, files_changed, plural, when};
pub use labels::{
    SessionLabelScope, device_name, master_name, profile_name, project_name, session_labels,
    session_name,
};
pub use local_server::{local_server, reported_context};
pub use permissions::{
    Action, commands_not_sandboxed, defaults_scope, defaults_summary, mode_effect, permission,
    reads_always_allowed,
};
pub use provider::{
    local_model_list_status, provider_kind, quantization, reasoning_level, sort_by, sort_partition,
};
pub use queue::{
    QueuePhase, delivery, item_kind, item_phase, lane_kind, outbox_state, queue_phase,
    queue_preview, queue_row_text,
};
pub use status::{
    approval_outcome, approval_state, attempt_state, block_abort_reason, device_kind,
    folder_shared, item_state, master_phase, mode, session_status, tool_effect, tool_status,
    turn_phase, version_mismatch, work_status, workspace_outcome,
};
pub use wording::{Case, NextStep, Wording};

mod chat;
mod close;
mod ending;
mod event;
mod failure;
mod folder;
mod format;
mod labels;
mod local_server;
mod permissions;
mod provider;
mod queue;
mod status;
mod wording;

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests;
