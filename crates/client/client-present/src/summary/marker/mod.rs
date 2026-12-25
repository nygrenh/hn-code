//! The marker where a summary applies, or where a run wrote none.
use crate::prelude::*;

use client_state::re_exports::TurnId;
use client_state::view::{
    ChoiceEnd, ContentView, ContextRootView, ContextSeed, RootStanding, SessionView, SummaryCause,
    SummaryProblem, SummaryState, SummaryView, TranscriptEntry, TurnPhase, UserMessageView,
    format_usd,
};

use crate::tokens;

use super::summary_problem;

/// Characters of a message that name it.
const NAME: usize = 60;

/// Heads the list of what the model still reads as it was written.
pub const KEPT_HEADING: &str = "Kept word for word";

/// What a marker says.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SummaryMarker {
    /// What happened.
    pub title: String,
    /// What it means and what it cost.
    pub lines: Vec<String>,
}

/// Marks `root` in the transcript.
pub fn root_marker(view: &SessionView, root: &ContextRootView) -> SummaryMarker {
    let standing = view.root_standing(root.id);
    let run = match &root.seed {
        ContextSeed::Plan => None,
        ContextSeed::Summary { run, .. } => view.summaries.run(*run),
    };
    let title = match (&root.seed, run) {
        (ContextSeed::Plan, _) => String::from("The model starts from the plan here"),
        (ContextSeed::Summary { .. }, Some(run)) => {
            format!("Earlier messages summarised by {}", run.model)
        }
        (ContextSeed::Summary { .. }, None) => String::from("Earlier messages summarised"),
    };
    let effect = match (standing, &root.seed) {
        (Some(RootStanding::Undone), ContextSeed::Plan) => {
            "Undone. The model reads the conversation before the plan again."
        }
        (Some(RootStanding::Undone), ContextSeed::Summary { .. }) => {
            "Undone. The model reads the older messages again."
        }
        (Some(RootStanding::Replaced), _) => "A later summary has taken its place.",
        (Some(RootStanding::InUse) | None, ContextSeed::Plan) => {
            "It does not read the messages above. You still can."
        }
        (Some(RootStanding::InUse) | None, ContextSeed::Summary { .. }) => {
            "The model reads the summary instead of the older messages above. You can still read them all."
        }
    };
    let mut lines = vec![effect.to_owned()];
    lines.extend(run.and_then(|run| reason(view, run)).map(str::to_owned));
    lines.extend(run.map(|run| {
        let before = format!("About {} tokens before", tokens(run.tokens_before));
        spent(run).map_or_else(|| before.clone(), |spent| format!("{before}, {spent}"))
    }));
    SummaryMarker { title, lines }
}

/// What a running summary waits for before the model starts on it.
pub fn summary_wait(run: &SummaryView) -> Option<Wording> {
    match run.state {
        SummaryState::Running {
            phase: Some(phase @ (TurnPhase::QueuedForModel | TurnPhase::WaitingForResource)),
            ahead,
        } => Some(crate::turn_phase(phase, ahead)),
        _ => None,
    }
}

/// Why a summary that no person asked for was started.
fn reason(view: &SessionView, run: &SummaryView) -> Option<&'static str> {
    let chosen = view.choices.all.iter().any(|choice| {
        let end = choice.ended.map(|ended| ended.end);
        choice.question.item == run.item && matches!(end, Some(ChoiceEnd::Answered { .. }))
    });
    match run.cause {
        // Whoever chose the writer knows why.
        _ if chosen => None,
        SummaryCause::Automatic => Some("Little of the model's space was left."),
        SummaryCause::Overflow => Some("The model refused the conversation as too long."),
        SummaryCause::Command | SummaryCause::Unknown(_) => None,
    }
}

/// Marks a run that has not written anything.
pub fn run_marker(view: &SessionView, run: &SummaryView) -> SummaryMarker {
    let reason = reason(view, run).map(str::to_owned);
    let SummaryState::Failed {
        problem, message, ..
    } = &run.state
    else {
        return SummaryMarker {
            title: String::from("Summarising earlier messages…"),
            lines: reason
                .into_iter()
                .chain(summary_wait(run).map(|wait| wait.headline.into_owned()))
                .chain(
                    run.focus
                        .iter()
                        .map(|focus| format!("With attention to: {focus}")),
                )
                .collect(),
        };
    };
    if *problem == SummaryProblem::Stopped {
        return SummaryMarker {
            title: String::from("The summary was stopped. Nothing was removed."),
            lines: reason
                .into_iter()
                .chain(spent(run).map(|spent| format!("It {spent}")))
                .collect(),
        };
    }
    let wording = summary_problem(*problem, Some(run.profile));
    let sentence = |text: &str| format!("{}.", text.trim_end_matches('.'));
    let mut lines: Vec<_> = reason.into_iter().collect();
    lines.push(sentence(&wording.headline));
    lines.extend(wording.detail.map(|detail| sentence(&detail)));
    let message = message.as_deref().map(str::trim);
    let message = message.filter(|text| !text.is_empty()).map(sentence);
    lines.extend(message.filter(|text| !lines.contains(text)));
    let advice = match run.cause {
        // Its response ended with it.
        SummaryCause::Overflow => None,
        SummaryCause::Automatic if *problem == SummaryProblem::Interrupted => None,
        SummaryCause::Automatic => Some("The response goes on without it while there is space."),
        SummaryCause::Command | SummaryCause::Unknown(_) => advice(*problem, wording.next),
    };
    lines.extend(advice.map(str::to_owned));
    lines.extend(spent(run).map(|spent| format!("It {spent}")));
    SummaryMarker {
        title: String::from("Could not summarise earlier messages. Nothing was removed."),
        lines,
    }
}

/// What to do about a summary that was not written.
const fn advice(problem: SummaryProblem, next: Option<NextStep>) -> Option<&'static str> {
    match problem {
        SummaryProblem::UnusableAnswer => {
            Some("Try again, or choose another model for this session first.")
        }
        SummaryProblem::NotSmaller => Some("Try again when the conversation is longer."),
        SummaryProblem::TooLong => Some("Choose a model with more space, or start a new session."),
        SummaryProblem::Interrupted => Some("Try again."),
        SummaryProblem::Stopped => None,
        SummaryProblem::Model(_) => match next {
            Some(NextStep::ReplaceKey { .. }) => {
                Some("Replace the key in the model profile, then try again.")
            }
            Some(NextStep::ReviewProfile) => Some("Check the model profile, then try again."),
            Some(NextStep::ChooseModel | NextStep::ChooseProfile) => {
                Some("Choose another model for this session, then try again.")
            }
            _ => Some("Try again later."),
        },
    }
}

/// What a run cost, when the provider reported it.
fn spent(run: &SummaryView) -> Option<String> {
    let cost = run.spent()?.usage.cost?;
    Some(format!("cost {}", format_usd(cost)))
}

/// Stands above the opened text.
pub fn summary_author(view: &SessionView, root: &ContextRootView) -> Option<String> {
    let ContextSeed::Summary { run, .. } = &root.seed else {
        return None;
    };
    let run = view.summaries.run(*run)?;
    Some(format!(
        "Written by the model {}. It can leave things out or get them wrong.",
        run.model
    ))
}

/// Names what the model still reads as it was written, beside the text of `root`.
///
/// Looks through the covered messages, so it is not for every frame.
pub fn kept_word_for_word(view: &SessionView, root: &ContextRootView) -> Vec<String> {
    let plan = root.plan.and_then(|plan| view.plans.get(plan));
    let mut kept: Vec<String> = plan
        .map(|plan| format!("The accepted plan: {}", plan.title))
        .into_iter()
        .collect();
    let messages = root.kept.iter().filter_map(|kept| {
        let mut entries = view.turns.iter().rev().flat_map(|turn| &turn.entries);
        let line = entries.find_map(|entry| match entry {
            TranscriptEntry::User(message) if message.message_id == kept.message => {
                Some(first_line(message))
            }
            _ => None,
        })?;
        Some(match kept.kept_bytes {
            None => format!("Your message \"{line}\""),
            Some(_) => format!("The start of your message \"{line}\""),
        })
    });
    kept.extend(messages);
    let parent = |turn: &TurnId| view.turn(*turn)?.parent;
    let after = std::iter::successors(Some(root.place.turn), parent)
        .take_while(|turn| *turn != root.anchor.turn)
        .count();
    match (after, root.anchor.round) {
        (0, None) => {}
        (0, Some(_)) => kept.push(String::from("The end of the last response")),
        (1, _) => kept.push(String::from("The last message, with its response")),
        (count, _) => kept.push(format!("The last {count} messages, with the responses")),
    }
    kept
}

fn first_line(message: &UserMessageView) -> String {
    let text = match &message.content {
        ContentView::Inline(text) => text,
        ContentView::Blob { preview, .. } => preview,
    };
    let text = text.trim();
    let line = text.lines().next().unwrap_or_default();
    let mut name: String = line.chars().take(NAME).collect();
    if name.len() < text.len() {
        name.push('…');
    }
    name
}

/// Opens the text of a summary.
pub const fn summary_show() -> &'static str {
    "Show summary"
}

/// Closes it again.
pub const fn summary_hide() -> &'static str {
    "Hide summary"
}

/// Stops a run.
pub const fn summary_stop() -> &'static str {
    "Stop"
}

/// Goes back to what the model read before `seed`.
pub const fn undo_label(seed: &ContextSeed) -> &'static str {
    match seed {
        ContextSeed::Plan => "Read the whole conversation",
        ContextSeed::Summary { .. } => "Undo summary",
    }
}

/// What the undo does.
pub const fn undo_effect(seed: &ContextSeed) -> &'static str {
    match seed {
        ContextSeed::Plan => {
            "The model reads the conversation before the plan again. Nothing is deleted. Automatic summaries wait until the space is full."
        }
        ContextSeed::Summary { .. } => {
            "The model reads the older messages again. The summary is not deleted. Automatic summaries wait until the space is full."
        }
    }
}

/// Takes the undo back.
pub const fn redo_label(seed: &ContextSeed) -> &'static str {
    match seed {
        ContextSeed::Plan => "Start from the plan again",
        ContextSeed::Summary { .. } => "Use summary again",
    }
}

/// What the redo does.
pub const fn redo_effect(seed: &ContextSeed) -> &'static str {
    match seed {
        ContextSeed::Plan => "The model reads the plan instead of the conversation before it.",
        ContextSeed::Summary { .. } => "The model reads the summary instead of the older messages.",
    }
}
