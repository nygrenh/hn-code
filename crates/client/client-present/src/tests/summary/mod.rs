//! What a marker, a refusal and the total say, and every reason that a summary was not written.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{DeviceId, ItemId, MessageId, ProfileId, TurnId};
use client_state::view::{
    Actor, ChoiceEnd, ChoiceView, ContentView, ContextAnchor, ContextPlace, ContextRootView,
    ContextSeed, CostView, EndedChoice, FailureClass, ItemKind, ItemState, KeptMessageView,
    LaneKind, MessageOrigin, Q, SessionView, SummaryCause, SummaryProblem, SummarySpent,
    SummaryState, SummaryView, SummaryWriter, TranscriptEntry, TurnPhase, UsageView,
    UserMessageView, WorkItemView,
};
use id_base::{ContextRootId, SummaryId};
use time_base::Timestamp;

use super::plan::{turn, view};
use crate::{
    SummariseText, failure_class, kept_word_for_word, root_marker, run_marker, session_cost,
    summarise_text, summary_author, summary_problem, summary_refusal,
};

const RUN: SummaryId = SummaryId::from_bytes([1; 16]);
const ROOT: ContextRootId = ContextRootId::from_bytes([2; 16]);

fn at() -> Timestamp {
    Timestamp::from_unix_millis(0).expect("the epoch")
}

fn spent(cents: u64) -> SummarySpent {
    SummarySpent {
        usage: UsageView {
            cost: Some(CostView::from_pico(cents * 10_000_000_000)),
            ..UsageView::default()
        },
        ..SummarySpent::default()
    }
}

fn run(state: SummaryState) -> SummaryView {
    SummaryView {
        id: RUN,
        item: ItemId::from_bytes([1; 16]),
        place: ContextPlace {
            turn: TurnId::from_bytes([2; 16]),
            before_round: None,
        },
        cause: SummaryCause::Command,
        focus: Some(String::from("the parser")),
        profile: ProfileId::from_bytes([1; 16]),
        provider_kind: String::from("openai"),
        model: String::from("gpt-6"),
        tokens_before: 99_000,
        by: Actor::Device(DeviceId::from_bytes([9; 32])),
        started_at: at(),
        state,
    }
}

fn failed(problem: SummaryProblem, message: Option<&str>) -> SummaryState {
    SummaryState::Failed {
        problem,
        message: message.map(str::to_owned),
        spent: spent(1),
        at: at(),
    }
}

/// Two responses, of which a summary covers the first.
fn summarised() -> SessionView {
    let mut turns = vec![turn(1, None), turn(2, Some(1))];
    for (turn, text) in turns
        .iter_mut()
        .zip(["fix the parser\nand test it", "go on"])
    {
        turn.usage.cost = Some(CostView::from_pico(20_000_000_000));
        turn.entries = vec![TranscriptEntry::User(UserMessageView {
            message_id: MessageId::from_bytes(*turn.id.as_bytes()),
            origin: MessageOrigin::TurnStart,
            content: ContentView::Inline(text.to_owned()),
            attachments: Vec::new(),
            sent_by: Actor::Master,
            at: at(),
        })];
    }
    let last = turns.last_mut().expect("the sample has turns");
    last.context_root = Some(ROOT);
    let mut view = view(turns, Vec::new());
    let written = SummaryState::Written {
        root: ROOT,
        spent: spent(3),
        at: at(),
    };
    view.summaries.runs = vec![Arc::new(run(written))];
    view.summaries.roots = vec![Arc::new(ContextRootView {
        id: ROOT,
        previous: None,
        place: ContextPlace {
            turn: TurnId::from_bytes([2; 16]),
            before_round: None,
        },
        anchor: ContextAnchor {
            turn: TurnId::from_bytes([1; 16]),
            round: None,
        },
        seed: ContextSeed::Summary {
            run: RUN,
            text: ContentView::Inline(String::from("## Goal")),
        },
        plan: None,
        kept: vec![KeptMessageView {
            message: MessageId::from_bytes([1; 16]),
            kept_bytes: None,
        }],
        at: at(),
    })];
    view
}

fn line(marker: &crate::SummaryMarker, at: usize) -> &str {
    marker.lines.get(at).expect("the marker has this line")
}

#[test]
fn a_marker_says_who_wrote_what_the_model_reads_and_what_stays() {
    let mut view = summarised();
    let root = Arc::clone(
        view.summaries
            .roots
            .first()
            .expect("the sample has a summary"),
    );
    let marker = root_marker(&view, &root);
    assert_eq!(marker.title, "Earlier messages summarised by gpt-6");
    assert!(line(&marker, 0).starts_with("The model reads the summary instead"));
    assert_eq!(line(&marker, 1), "About 99k tokens before, cost $0.03");
    let author = summary_author(&view, &root).expect("a model wrote it");
    assert!(author.contains("model gpt-6"), "{author}");
    assert_eq!(
        kept_word_for_word(&view, &root),
        [
            "Your message \"fix the parser…\"",
            "The last message, with its response"
        ]
    );
    Arc::make_mut(view.turns.last_mut().expect("the sample has turns")).context_root = None;
    let marker = root_marker(&view, &root);
    assert!(line(&marker, 0).starts_with("Undone."), "{marker:?}");
}

#[test]
fn a_run_that_wrote_nothing_says_that_nothing_was_removed_and_what_to_do() {
    let nothing = view(Vec::new(), Vec::new());
    let mut queued = run(SummaryState::Running {
        phase: Some(TurnPhase::QueuedForModel),
        ahead: Some(2),
    });
    queued.focus = None;
    assert_eq!(
        run_marker(&nothing, &queued).lines,
        ["Waiting for the model, 2 ahead"]
    );
    let running = run_marker(&nothing, &run(SummaryState::STARTED));
    assert!(running.title.starts_with("Summarising"));
    assert_eq!(running.lines, ["With attention to: the parser"]);
    let class = SummaryProblem::Model(FailureClass::ProviderAuth);
    let marker = run_marker(&nothing, &run(failed(class, Some("no such key"))));
    assert!(marker.title.ends_with("Nothing was removed."));
    let said = marker.lines.join(" ");
    assert!(said.contains("no such key.") && said.contains("then try again."));
    // One that no person asked for is not theirs to try again.
    let mut automatic = run(failed(class, Some("no such key")));
    automatic.cause = SummaryCause::Automatic;
    let said = run_marker(&nothing, &automatic).lines.join(" ");
    assert!(said.contains("goes on without it") && !said.contains("try again"));
    automatic.state = failed(SummaryProblem::Interrupted, None);
    let said = run_marker(&nothing, &automatic).lines.join(" ");
    assert!(!said.contains("goes on"), "{said}");
    let stopped = run_marker(&nothing, &run(failed(SummaryProblem::Stopped, None)));
    assert!(stopped.title.starts_with("The summary was stopped"));
}

#[test]
fn the_total_counts_the_summary_and_is_left_out_when_one_response_is_all() {
    let mut view = summarised();
    let last = Arc::clone(view.turns.last().expect("the sample has turns"));
    let total = session_cost(&view, &last);
    assert_eq!(total.as_deref(), Some("$0.07 for the whole session"));
    view.summaries.runs.clear();
    view.turns.remove(0);
    assert_eq!(session_cost(&view, &last), None);
}

#[test]
fn the_typed_command_takes_either_spelling_and_a_focus() {
    let ask = |focus: Option<&str>| Some(SummariseText::Ask(focus.map(str::to_owned)));
    assert_eq!(summarise_text(" /summarise "), ask(None));
    assert_eq!(
        summarise_text("/summarize the  parser"),
        ask(Some("the  parser"))
    );
    assert_eq!(summarise_text("/summarised"), None);
    assert_eq!(summarise_text("please /summarise"), None);
    let long = format!("/summarise {}", "x".repeat(2_049));
    assert_eq!(summarise_text(&long), Some(SummariseText::FocusTooLong));
}

#[test]
fn a_refusal_repeats_the_reason_and_a_failed_run_is_left_to_its_marker() {
    let item = |kind, class, message: &str| WorkItemView {
        id: Q::new(summarised().session.master(), ItemId::from_bytes([1; 16])),
        lane: LaneKind::Turn,
        lane_key: None,
        kind,
        position: 0,
        state: ItemState::Failed,
        failure_class: Some(class),
        effects: None,
        outcome_message: Some(message.to_owned()),
        ended_by: None,
        revision: 1,
        delivery: None,
        overrides: None,
        preview: String::new(),
        turn: None,
        retry_of: None,
        submitted_by: Actor::Master,
        submitted_at: at(),
        last_edited_by: None,
        updated_at: at(),
    };
    let said = |item: &WorkItemView| summary_refusal(item).and_then(|wording| wording.detail);
    let nothing = item(ItemKind::Summarise, FailureClass::Rejected, "nothing new.");
    assert_eq!(said(&nothing).as_deref(), Some("Nothing new."));
    let none = item(ItemKind::Summarise, FailureClass::NoProfile, "No model.");
    assert!(said(&none).is_some_and(|text| text.contains("try again")));
    let ran = item(ItemKind::Summarise, FailureClass::SummaryFailed, "");
    assert_eq!(said(&ran), None);
    let message = item(ItemKind::Turn, FailureClass::Rejected, "gone");
    assert_eq!(said(&message), None);
}

#[test]
fn every_problem_has_its_own_words_and_a_models_failure_those_of_its_class() {
    let problems = [
        SummaryProblem::UnusableAnswer,
        SummaryProblem::NotSmaller,
        SummaryProblem::TooLong,
        SummaryProblem::Stopped,
        SummaryProblem::Interrupted,
        SummaryProblem::Model(FailureClass::ProviderBilling),
    ];
    let mut said: Vec<_> = problems
        .iter()
        .map(|problem| summary_problem(*problem, None).headline)
        .collect();
    assert_eq!(
        said.last(),
        Some(&failure_class(FailureClass::ProviderBilling, None).headline)
    );
    said.sort();
    said.dedup();
    assert_eq!(said.len(), problems.len());
}

#[test]
fn a_summary_no_person_asked_for_says_why_it_was_written() {
    let mut view = summarised();
    let root = Arc::clone(view.summaries.roots.first().expect("a root"));
    let space = "Little of the model's space was left.";
    let refused = "The model refused the conversation as too long.";
    for (cause, why) in [
        (SummaryCause::Automatic, Some(space)),
        (SummaryCause::Overflow, Some(refused)),
        (SummaryCause::Command, None),
    ] {
        let mut asked = run(SummaryState::STARTED);
        asked.cause = cause;
        asked.focus = None;
        let written = view.summaries.runs.first_mut().expect("a run");
        Arc::make_mut(written).cause = cause;
        let said = |lines: Vec<String>| lines.iter().any(|line| Some(line.as_str()) == why);
        assert_eq!(said(root_marker(&view, &root).lines), why.is_some());
        assert_eq!(said(run_marker(&view, &asked).lines), why.is_some());
        asked.state = failed(SummaryProblem::UnusableAnswer, None);
        assert_eq!(said(run_marker(&view, &asked).lines), why.is_some());
        asked.state = failed(SummaryProblem::Stopped, None);
        assert_eq!(said(run_marker(&view, &asked).lines), why.is_some());
    }
    // Without the summary the refused response cannot go on.
    let mut overflow = run(failed(SummaryProblem::UnusableAnswer, None));
    overflow.cause = SummaryCause::Overflow;
    let said = run_marker(&view, &overflow).lines.join(" ");
    assert!(
        !said.contains("goes on") && !said.contains("ry again"),
        "{said}"
    );
}

#[test]
fn a_summary_whose_writer_was_chosen_needs_no_reason() {
    let mut view = summarised();
    let mut chosen = run(SummaryState::STARTED);
    chosen.cause = SummaryCause::Automatic;
    chosen.focus = None;
    let mut question = super::choice::question();
    question.item = chosen.item;
    let end = ChoiceEnd::Answered {
        writer: SummaryWriter::Old,
        by: Actor::Master,
    };
    view.choices.all = vec![Arc::new(ChoiceView {
        question,
        asked_at: at(),
        ended: Some(EndedChoice { end, at: at() }),
    })];
    assert!(run_marker(&view, &chosen).lines.is_empty());
}
