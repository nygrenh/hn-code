//! Shared human-readable wording and formatters for client views.
#![forbid(unsafe_code)]
#![deny(clippy::use_debug)]

pub use change::{
    ChangeLine, ChangeMark, ProposedChange, change_cut, change_headline, change_missing,
    change_path, change_unreadable, new_text_instead, reading_change,
};
pub use chat::{
    ApprovalAnswer, ToolKind, approval_answer, approval_question, args_folder, args_line,
    args_subject, composer_hint, copy_message, copy_reply, edit_message, file_change_verb,
    mode_picker, model_picker, more_changed_files, regenerate, remember_heading, remember_label,
    row_line, session_model, thinking, tool_change, tool_kind, tool_line, tool_request,
    tool_result, tool_subject, tool_verb, turn_changes, working,
};
pub use choice::{
    ActionNews, ChoiceAnswer, ChoiceCard, ChoiceStep, ChoiceWatch, EndedQuestion, choice_answer,
    choice_ask, choice_card, choice_closed, choice_ended, choice_open, choice_reason,
    choice_remove, choice_reread, choice_size, choice_taken, choice_target, choice_unsent,
    choice_waiting,
};
pub use close::{CloseLead, UNSAVED_ROW, Unsaved, unsaved_changes};
pub use context::{
    UsageDetail, UsageSummary, context_advice, context_bar, context_details, context_left_out,
    context_title, context_unknown, context_usage, tokens,
};
pub use ending::{
    Ending, effects, failure_class, provider_quote, reply_cut, turn_ending, turn_outcome,
};
pub use environment::{
    activation_effect, all_inputs, capture_facts, capture_state, capture_warning, clear_effect,
    environment_badge, environment_failure, environment_intro, environment_problem,
    environment_state, environment_title, inactive_rule, inactive_rules, rule_scope,
    short_environment, short_source, source_facts, waiting_capture,
};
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
    Action, add_nothing, change_defaults, commands_not_sandboxed, defaults_mode_heading,
    defaults_model_heading, defaults_permissions_heading, defaults_scope, defaults_summary,
    defaults_title, mode_effect, permission, reading_defaults, reads_always_allowed,
    session_permissions_chip, session_permissions_lines, session_permissions_now,
};
pub use plan::{
    PlanChoice, next_waiting, plan_decided, plan_heading, plan_hint, plan_mode_effect,
    plan_note_hint, plan_ready, plan_refusal, plan_sending, plan_show_all, plan_show_less,
    plan_start, plan_status, plan_still_open, plan_waiting, plan_waits_for_turn, turn_running,
    work_line, work_start,
};
pub use provider::{
    local_model_list_status, provider_kind, quantization, reasoning_level, sort_by, sort_partition,
    window_source,
};
pub use queue::{
    QueuePhase, delivery, follow_up_sending, follow_up_waiting, item_kind, item_phase, lane_kind,
    outbox_state, queue_phase, queue_preview, queue_row_text,
};
pub use scratch::{
    ScratchFolder, ScratchOpen, ScratchShown, ScratchStep, hidden, scratch_about,
    scratch_beside_plan, scratch_binary, scratch_closed, scratch_empty, scratch_empty_file,
    scratch_facts, scratch_failure, scratch_in_plan, scratch_listed, scratch_name, scratch_paths,
    scratch_reading, scratch_shown, scratch_text, scratch_title, scripts_ended, visible_name,
    visible_text,
};
pub use script::{
    ScriptPages, ahead_limits, args_unavailable, call_count, call_line, call_title,
    children_finished, deny_all, fetching_args, fetching_source, file_counts, in_flight,
    incomplete_args, incomplete_source, latest_child, next_approval, running_ahead, runs_script,
    script_counts, script_line, script_short_description, script_source, script_title, source_in,
    source_start, source_unavailable, steer_pending, title_in, waiting_ahead, waiting_for_approval,
};
pub use server::{first_token_limit, model_server_settings, queue_order, requests_at_once};
pub use setup::{
    LaunchStep, StartBlock, address_label, change_model, checking_key, choose_another_folder,
    choose_folder, folder_fact, folder_picker_title, folder_remote, key_help, key_refused,
    launch_failed, launch_progress, look_again, looking_for_server, model_connected, model_heading,
    model_id_label, new_session_title, open_folder, project_heading, saved_model, service,
    session_model_heading, setup_title, setup_waiting, start_blocked, start_coding, start_session,
    use_found_server, use_something_else,
};
pub use status::{
    approval_outcome, approval_state, attempt_state, block_abort_reason, device_kind,
    folder_shared, item_state, master_phase, mode, session_badge, session_status, tool_effect,
    tool_status, turn_phase, version_mismatch, work_status, workspace_outcome,
};
pub use summary::{
    KEPT_HEADING, SummariseText, SummaryMarker, kept_word_for_word, no_summary, redo_effect,
    redo_label, redo_unavailable, root_changed, root_marker, root_text, run_marker, session_cost,
    summarise_effect, summarise_label, summarise_running, summarise_text, summary_author,
    summary_hide, summary_problem, summary_refusal, summary_show, summary_stop, summary_wait,
    summary_waits, undo_effect, undo_label, undo_unavailable,
};
pub use wording::{Case, NextStep, Wording};

mod change;
mod chat;
mod choice;
mod close;
mod context;
mod ending;
mod environment;
mod event;
mod failure;
mod folder;
mod format;
mod labels;
mod local_server;
mod permissions;
mod plan;
mod provider;
mod queue;
mod scratch;
mod script;
mod server;
mod setup;
mod status;
mod summary;
mod wording;

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests;
