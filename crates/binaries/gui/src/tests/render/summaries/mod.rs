//! Every state of a summary, and what asks for one, drawn wide and narrow in both themes.
use crate::prelude::*;

use client_state::re_exports::BlobDigest;
use std::sync::Arc;

use client_state::view::{
    BlobRefView, ContentView, ItemKind, ItemState, SummaryCause, SummaryHold, SummaryProblem,
    SummaryState, TurnPhase, UsageLevel,
};

use crate::app::{App, Message};
use crate::conversation::keys::{RowId, RowKey};
use crate::demo::summary::{ROOT, SUMMARY, Stage, between_steps, summarised};

use super::plans::{expect, expect_none, showing, texts};

fn at(stage: &Stage) -> App {
    with(stage, ContentView::Inline(SUMMARY.into()))
}

fn with(stage: &Stage, body: ContentView) -> App {
    let session = crate::demo::model().unwrap().newest().unwrap();
    showing(summarised(session, stage, body).unwrap())
}

fn open(app: &mut App) {
    let session = app.active.unwrap();
    let row = RowId::Root(ROOT);
    drop(app.update(Message::ToggleRow(RowKey { session, row })));
}

fn position(texts: &[String], wanted: &str) -> usize {
    let found = texts.iter().position(|text| text.contains(wanted));
    found.unwrap_or_else(|| panic!("missing {wanted}: {texts:#?}"))
}

#[test]
fn a_running_summary_shows_and_can_be_stopped() {
    let seen = texts(&mut at(&Stage::Running), "summary-running");
    expect(&seen, &["Summarising", "the retry limits", "Stop"]);
    expect_none(&seen, &["Undo", "Show summary"]);
}

#[test]
fn a_marker_stands_where_the_summary_applies_and_keeps_the_older_part() {
    let mut app = at(&Stage::Written { followed: true });
    let seen = texts(&mut app, "summary-written");
    let marker = position(&seen, "Earlier messages summarised by gpt-5-mini");
    // The footer of each response; its text is drawn by the Markdown view.
    let footers = |texts: &[String]| texts.iter().filter(|text| *text == "claude, 9.0s").count();
    let (above, below) = seen.split_at(marker);
    assert_eq!((footers(above), footers(below)), (2, 1), "{seen:#?}");
    expect(&seen, &["Show summary", "Undo summary"]);
    expect_none(&seen, &["•", client_present::KEPT_HEADING]);
}

#[test]
fn an_open_marker_shows_the_text_its_author_and_what_is_kept() {
    let mut app = at(&Stage::Written { followed: false });
    open(&mut app);
    let seen = texts(&mut app, "summary-open");
    expect(
        &seen,
        &[
            "Hide summary",
            "•",
            "model gpt-5-mini",
            client_present::KEPT_HEADING,
            "Your message",
        ],
    );
}

#[test]
fn an_undone_summary_offers_the_way_back() {
    let seen = texts(&mut at(&Stage::Undone), "summary-undone");
    expect(&seen, &["Undone.", "Use summary again"]);
    expect_none(&seen, &["Undo summary"]);
}

#[test]
fn a_failed_summary_says_why_and_can_be_repeated() {
    let stage = Stage::Failed(SummaryProblem::UnusableAnswer);
    let seen = texts(&mut at(&stage), "summary-failed");
    expect(&seen, &["Try again"]);
}

#[test]
fn a_long_text_says_that_it_is_being_read() {
    let blob = BlobRefView {
        digest: BlobDigest::of(SUMMARY.as_bytes()),
        size: SUMMARY.len() as u64,
        media_type: "text/markdown".into(),
    };
    let preview = "## Goal".into();
    let mut app = with(
        &Stage::Written { followed: false },
        ContentView::Blob { blob, preview },
    );
    open(&mut app);
    expect(
        &texts(&mut app, "summary-reading"),
        &["Reading the summary"],
    );
}

#[test]
fn the_details_offer_a_summary() {
    let mut app = at(&Stage::Undone);
    drop(app.update(Message::ContextDetails(true)));
    let seen = texts(&mut app, "summary-details");
    expect(
        &seen,
        &["Summarise now", client_present::summarise_effect()],
    );
}

#[test]
fn a_summary_that_waits_for_the_response_is_listed() {
    use crate::tests::live::queue::{entry, item, queue_view, show};
    let mut app = at(&Stage::Undone);
    let session = app.active.unwrap();
    let mut waiting = item(session, 1, ItemState::Queued, 1);
    waiting.kind = ItemKind::Summarise;
    waiting.delivery = None;
    show(&mut app, queue_view(session, vec![entry(waiting)]));
    let seen = texts(&mut app, "summary-waits");
    expect(&seen, &[client_present::summary_waits()]);
}

fn inside(stage: &Stage, cause: SummaryCause) -> App {
    let session = crate::demo::model().unwrap().newest().unwrap();
    showing(between_steps(session, stage, cause).unwrap())
}

const SPACE: &str = "Little of the model's space was left.";
const REFUSED: &str = "The model refused the conversation as too long.";

#[test]
fn a_summary_between_two_steps_shows_its_wait_and_can_be_stopped() {
    let session = crate::demo::model().unwrap().newest().unwrap();
    let mut view = between_steps(session, &Stage::Running, SummaryCause::Automatic).unwrap();
    let mut started = showing(view.clone());
    let seen = texts(&mut started, "summary-automatic-running");
    let line = seen
        .iter()
        .filter(|text| *text == "Summarising earlier messages…");
    assert_eq!(line.count(), 2, "the marker and the line below: {seen:#?}");
    expect(&seen, &[SPACE, "Stop"]);
    expect_none(&seen, &["Working…"]);
    let run = Arc::make_mut(&mut view.summaries.runs[0]);
    run.state = SummaryState::Running {
        phase: Some(TurnPhase::QueuedForModel),
        ahead: Some(2),
    };
    let seen = texts(&mut showing(view), "summary-automatic-waiting");
    expect(
        &seen,
        &[
            // A narrow window cuts the line; the marker above has all of it.
            "Summarising earlier messages: waiting for the m",
            "Waiting for the model, 2 ahead",
        ],
    );
}

#[test]
fn an_automatic_summary_leaves_its_marker_between_the_steps() {
    let stage = Stage::Written { followed: false };
    for (cause, name, why) in [
        (SummaryCause::Automatic, "summary-automatic", SPACE),
        (SummaryCause::Overflow, "summary-overflow", REFUSED),
    ] {
        let seen = texts(&mut inside(&stage, cause), name);
        let marker = position(&seen, "Earlier messages summarised by gpt-5-mini");
        assert!(marker < position(&seen, "Working…"), "{seen:#?}");
        expect(&seen, &[why, "Show summary"]);
        expect_none(&seen, &["Undo summary"]);
    }
}

#[test]
fn a_failed_automatic_summary_offers_nothing_to_repeat() {
    let stage = Stage::Failed(SummaryProblem::UnusableAnswer);
    let mut app = inside(&stage, SummaryCause::Automatic);
    let seen = texts(&mut app, "summary-automatic-failed");
    expect(&seen, &["Nothing was removed", SPACE, "goes on without it"]);
    expect_none(&seen, &["Try again"]);
    let mut app = inside(&stage, SummaryCause::Overflow);
    let seen = texts(&mut app, "summary-overflow-failed");
    expect(&seen, &["Nothing was removed", REFUSED]);
    expect_none(&seen, &["Try again", "goes on without it"]);
}

#[test]
fn after_an_undo_the_space_says_that_automatic_summaries_wait() {
    let session = crate::demo::model().unwrap().newest().unwrap();
    let body = ContentView::Inline(SUMMARY.into());
    let mut view = summarised(session, &Stage::Undone, body).unwrap();
    let usage = view.context.as_mut().unwrap();
    usage.hold = SummaryHold::UntilFull;
    usage.level = UsageLevel::Near;
    usage.until_summary = 9_000;
    let mut app = showing(view);
    drop(app.update(Message::ContextDetails(true)));
    let seen = texts(&mut app, "space-held");
    expect(
        &seen,
        &[
            "automatic summaries wait until it is full",
            "after about 9k more tokens",
        ],
    );
}
