//! Summaries as text and JSON.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_present::{
    KEPT_HEADING, SummaryMarker, kept_word_for_word, root_marker, summary_author,
};
use client_state::view::{
    ContextRootView, ContextSeed, RootStanding, SessionView, SummaryState, SummaryView,
};
use serde_json::{Value, json};

use super::actor;
use super::money::usage;

/// A marker, one line each.
pub(crate) fn marker_lines(marker: SummaryMarker) -> Vec<String> {
    let mut lines = vec![marker.title];
    lines.extend(marker.lines);
    lines
}

/// The marker of `root`, its text and what stays word for word beside it.
pub(crate) fn summary_lines(view: &SessionView, root: &ContextRootView, text: &str) -> Vec<String> {
    let mut lines = marker_lines(root_marker(view, root));
    lines.extend(summary_author(view, root));
    lines.push(String::new());
    lines.push(tui_inline::sanitize(text.trim_end()));
    let kept = kept_word_for_word(view, root);
    if !kept.is_empty() {
        lines.push(String::new());
        lines.push(format!("{KEPT_HEADING}:"));
        lines.extend(kept.iter().map(|kept| format!("- {kept}")));
    }
    lines
}

/// What later requests start from; `text` when it was read whole.
pub(crate) fn context_root(
    view: &SessionView,
    root: &ContextRootView,
    text: Option<&str>,
) -> Value {
    let standing = view.root_standing(root.id).map(|standing| match standing {
        RootStanding::InUse => "in_use",
        RootStanding::Replaced => "replaced",
        RootStanding::Undone => "undone",
    });
    let (kind, run) = match &root.seed {
        ContextSeed::Plan => ("plan", None),
        ContextSeed::Summary { run, .. } => ("summary", view.summaries.run(*run)),
    };
    json!({
        "id": root.id.to_string(),
        "kind": kind,
        "standing": standing,
        "after_turn": root.place.turn.to_string(),
        "before_round": root.place.before_round,
        "covers_to_turn": root.anchor.turn.to_string(),
        "covers_to_round": root.anchor.round,
        "plan": root.plan.map(|plan| plan.to_string()),
        "kept_messages": root.kept.iter().map(|kept| json!({
            "message": kept.message.to_string(),
            "kept_bytes": kept.kept_bytes,
        })).collect::<Vec<_>>(),
        "at": root.at.to_string(),
        "text": text,
        "run": run.map(summary_run),
    })
}

/// One run that writes, wrote or failed to write a summary.
pub(crate) fn summary_run(run: &SummaryView) -> Value {
    let (state, problem, message) = match &run.state {
        SummaryState::Running { .. } => ("running", None, None),
        SummaryState::Written { .. } => ("written", None, None),
        SummaryState::Failed {
            problem, message, ..
        } => {
            let wording = client_present::summary_problem(*problem, None);
            ("failed", Some(wording.headline), message.clone())
        }
    };
    let spent = run.spent();
    json!({
        "id": run.id.to_string(),
        "item": run.item.to_string(),
        "cause": run.cause.wire_name(),
        "state": state,
        "problem": problem,
        "message": message,
        "focus": run.focus,
        "model": run.model,
        "profile": run.profile.to_string(),
        "by": actor(run.by),
        "tokens_before": run.tokens_before,
        "usage": spent.map(|spent| usage(spent.usage)),
        "requests": spent.map(|spent| spent.requests),
    })
}
