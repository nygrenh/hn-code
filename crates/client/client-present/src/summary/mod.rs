//! What clients say about summaries of a conversation.
use crate::prelude::*;

use client_state::re_exports::ProfileId;
use client_state::view::{
    ContentView, ContextRootView, ContextSeed, FailureClass, ItemKind, ItemState, RootStanding,
    SessionView, SummaryProblem, TurnView, WorkItemView, WorkStatus, format_usd,
};

use id_base::ContextRootId;

use crate::ending::failure_class;

pub use command::{SummariseText, summarise_text};
pub(crate) use marker::opening_line;
pub use marker::{
    KEPT_HEADING, SummaryMarker, kept_word_for_word, redo_effect, redo_label, root_marker,
    run_marker, summary_author, summary_hide, summary_show, summary_stop, summary_wait,
    undo_effect, undo_label,
};

mod command;
mod marker;

/// The action that asks for a summary now.
pub const fn summarise_label() -> &'static str {
    "Summarise now"
}

/// What a summary does.
pub const fn summarise_effect() -> &'static str {
    "The model writes a summary and reads it instead of the older messages. You keep them all, and you can undo it."
}

/// Why asking again would change nothing now.
pub const fn summarise_running() -> &'static str {
    "A summary is being written"
}

/// Follows a request for a summary while a response runs.
pub const fn summary_waits() -> &'static str {
    "The summary starts when the current response is finished."
}

/// Why there is nothing to undo now.
pub fn undo_unavailable(view: &SessionView) -> &'static str {
    match WorkStatus::of(view) {
        Some(_) => "Wait until the response is finished, then undo the summary.",
        None => "There is no summary to undo.",
    }
}

/// Why nothing that was undone can come back now.
pub fn redo_unavailable(view: &SessionView) -> &'static str {
    match WorkStatus::of(view) {
        Some(_) => "Wait until the response is finished, then use the summary again.",
        None => "There is no undone summary to use again.",
    }
}

/// Says that nothing was summarised.
pub const fn no_summary() -> &'static str {
    "There is no summary in this conversation."
}

/// The text that the model reads at `root`; `None` when its plan is unknown.
pub fn root_text(view: &SessionView, root: &ContextRootView) -> Option<ContentView> {
    match &root.seed {
        ContextSeed::Summary { text, .. } => Some(text.clone()),
        ContextSeed::Plan => {
            let plan = view.plans.get(root.plan?)?;
            Some(ContentView::Inline(plan.body.clone()))
        }
    }
}

/// What the switch from the root `before` to the current one does. Another client may have made it.
pub fn root_changed(view: &SessionView, before: Option<ContextRootId>) -> Option<&'static str> {
    let now = view.current_root();
    if now.map(|root| root.id) == before {
        return None;
    }
    let undone = before
        .filter(|id| view.root_standing(*id) == Some(RootStanding::Undone))
        .and_then(|id| view.summaries.root(id));
    match undone {
        Some(root) => Some(undo_effect(&root.seed)),
        None => now.map(|root| redo_effect(&root.seed)),
    }
}

/// What the whole session cost so far, when that is more than `turn` alone.
pub fn session_cost(view: &SessionView, turn: &TurnView) -> Option<String> {
    let total = view.total_usage().cost?;
    (turn.usage.cost != Some(total)).then(|| format!("{} for the whole session", format_usd(total)))
}

/// Why a summary, its undo or its return was refused before anything happened, and what to do.
/// `None` for every other item. A run that failed says so at its marker.
pub fn summary_refusal(item: &WorkItemView) -> Option<Wording> {
    if item.state != ItemState::Failed || item.failure_class == Some(FailureClass::SummaryFailed) {
        return None;
    }
    let headline = match item.kind {
        ItemKind::Summarise => "Not summarised",
        ItemKind::SelectContextRoot => "Nothing changed",
        _ => return None,
    };
    let mut detail = item.outcome_message.clone().unwrap_or_default();
    detail = Case::Sentence.apply(detail.trim_end_matches('.'));
    match item.failure_class {
        Some(FailureClass::NoProfile) => {
            detail.push_str(". Choose one for this session, then try again");
        }
        Some(FailureClass::Internal) => detail.push_str(". Try again"),
        _ => {}
    }
    Some(Wording::label(headline).with_detail(format!("{detail}.")))
}

/// The cause of a summary that was not written, and a relevant action. `profile` is the
/// writer's. The master's message says more and can be shown as the detail.
pub fn summary_problem(problem: SummaryProblem, profile: Option<ProfileId>) -> Wording {
    match problem {
        SummaryProblem::Model(class) => failure_class(class, profile),
        SummaryProblem::UnusableAnswer => {
            Wording::label("The model did not write a usable summary").with_next(NextStep::Retry)
        }
        SummaryProblem::NotSmaller => Wording::label("The summary would not have freed any space"),
        SummaryProblem::TooLong => {
            Wording::label("The conversation is too long for this model to summarise")
                .with_next(NextStep::ChooseModel)
        }
        SummaryProblem::Stopped => Wording::label("The summary was stopped"),
        SummaryProblem::Interrupted => {
            Wording::label("The master stopped while the summary was being written")
                .with_next(NextStep::Retry)
        }
    }
}
