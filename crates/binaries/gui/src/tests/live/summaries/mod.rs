//! Summaries: what is sent, refusals, stopping, and reading a long text.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::BlobDigest;
use client_state::view::{
    BlobChunkView, BlobRefView, ClientEvent, ContentView, ContextChoice, Intent, IntentId,
    IntentReply, IntentStatus, ItemKind, ItemState, Mutation, MutationKind, PendingState,
    PendingView, ReadRequest, Replayed, StopRequest, SummaryCause, Target,
};

use crate::app::{App, Availability, CommandId, Message};
use crate::conversation::keys::{RowId, RowKey};
use crate::demo::summary::{ROOT, SUMMARY, Stage, between_steps, summarised};
use crate::summaries::SummaryMsg;
use crate::tests::render::plans::{expect, show as show_view, texts};

use super::queue::{entry, item, queue_view, show};
use super::{Recorder, connected, type_text};

fn with(stage: &Stage, body: ContentView) -> (App, Arc<Recorder>) {
    let (mut app, recorder) = connected();
    let session = app.active.unwrap();
    show_view(&mut app, summarised(session, stage, body).unwrap());
    recorder.take();
    (app, recorder)
}

fn at(stage: &Stage) -> (App, Arc<Recorder>) {
    with(stage, ContentView::Inline(SUMMARY.into()))
}

const IN_USE: Stage = Stage::Written { followed: false };

fn answer(app: &mut App, id: IntentId, reply: IntentReply) -> iced::Task<Message> {
    let status = IntentStatus::Completed(reply);
    let action = None;
    app.update(Message::Client(ClientEvent::Intent { id, status, action }))
}

#[test]
fn the_message_field_takes_the_command_with_its_focus() {
    let (mut app, recorder) = at(&Stage::Undone);
    let session = app.active.unwrap();
    type_text(&mut app, "/summarise the retry limits");
    drop(app.update(Message::Send));
    assert_eq!(
        recorder.take(),
        [Intent::Mutate(Mutation::Summarise {
            session,
            focus: Some("the retry limits".into()),
        })]
    );
    assert!(app.input.text().trim().is_empty());
}

#[test]
fn a_running_summary_can_be_stopped_and_no_second_one_starts() {
    let (mut app, recorder) = at(&Stage::Running);
    let stop = app.command(CommandId::Stop).availability;
    assert_eq!(stop, Availability::Ready);
    let summarise = app.command(CommandId::Summarise).availability;
    let busy = client_present::summarise_running();
    assert_eq!(summarise, Availability::Disabled(busy));
    drop(app.update(Message::Summary(SummaryMsg::Ask(None))));
    type_text(&mut app, "/summarise");
    drop(app.update(Message::Send));
    assert!(app.send_failure.is_some());
    assert!(app.input.text().contains("/summarise"), "the text stays");
    assert_eq!(recorder.take(), []);
    drop(app.run_command(CommandId::Stop));
    assert!(matches!(
        recorder.take()[..],
        [Intent::Mutate(Mutation::Stop { .. })]
    ));
}

#[test]
fn a_summary_between_two_steps_is_stopped_with_its_response() {
    let (mut app, recorder) = connected();
    let session = app.active.unwrap();
    let view = between_steps(session, &Stage::Running, SummaryCause::Automatic).unwrap();
    show_view(&mut app, view);
    recorder.take();
    assert!(app.show_stop());
    drop(app.run_command(CommandId::Stop));
    assert!(matches!(
        recorder.take()[..],
        [Intent::Mutate(Mutation::Stop {
            request: StopRequest::RunningTurn,
            ..
        })]
    ));
}

#[test]
fn undo_goes_out_once() {
    let (mut app, recorder) = at(&IN_USE);
    let session = app.active.unwrap();
    let choice = app.model.transcript(session).unwrap().undo_root().unwrap();
    let undo = || Message::Summary(SummaryMsg::Select(session, choice));
    drop(app.update(undo()));
    let target = Target::Session(session);
    let pending = PendingView {
        intent: IntentId::new(1),
        kind: MutationKind::SelectContextRoot,
        state: PendingState::Queued,
    };
    Arc::make_mut(&mut app.model)
        .test_pending
        .insert(target, pending);
    drop(app.update(undo()));
    let ContextChoice { turn, root } = choice;
    assert_eq!(root, None);
    assert_eq!(
        recorder.take(),
        [Intent::Mutate(Mutation::SelectContextRoot {
            session,
            turn,
            root,
        })]
    );
}

#[test]
fn a_refusal_in_the_queue_is_told_once_with_its_reason() {
    let (mut app, recorder) = at(&IN_USE);
    let session = app.active.unwrap();
    drop(app.update(Message::Summary(SummaryMsg::Ask(None))));
    let (id, _) = recorder.take_ids().pop().unwrap();
    let mut asked = item(session, 1, ItemState::Queued, 1);
    asked.kind = ItemKind::Summarise;
    let reply = IntentReply::Enqueued(Box::new(asked.clone()), Replayed::No);
    drop(answer(&mut app, id, reply));
    show(&mut app, queue_view(session, vec![entry(asked.clone())]));
    let cards = app.feedback.cards().len();
    asked.state = ItemState::Failed;
    asked.outcome_message = Some("There is nothing new to summarise.".into());
    for _ in 0..2 {
        show(&mut app, queue_view(session, vec![entry(asked.clone())]));
    }
    assert_eq!(app.feedback.cards().len(), cards + 1);
    let seen = texts(&mut app, "summary-refused");
    expect(&seen, &["There is nothing new to summarise."]);
}

#[test]
fn a_long_text_is_read_in_pieces_and_freed_when_closed() {
    let body = SUMMARY.repeat(4);
    let blob = BlobRefView {
        digest: BlobDigest::of(body.as_bytes()),
        size: body.len() as u64,
        media_type: "text/markdown".into(),
    };
    let content = ContentView::Blob {
        blob: blob.clone(),
        preview: "## Goal".into(),
    };
    let (mut app, recorder) = with(&IN_USE, content);
    let session = app.active.unwrap();
    for master in &mut Arc::make_mut(&mut app.model).masters {
        master.max_blob_chunk = Some(100);
    }
    let toggle = || {
        Message::ToggleRow(RowKey {
            session,
            row: RowId::Root(ROOT),
        })
    };
    drop(app.update(toggle()));
    let mut reads = 0;
    while let Some((id, intent)) = recorder.take_ids().pop() {
        let Intent::Read(ReadRequest::ReadBlob { offset, len, .. }) = intent else {
            panic!("not a blob read: {intent:?}");
        };
        reads += 1;
        let from = usize::try_from(offset).unwrap();
        let to = body.len().min(from + len as usize);
        let chunk = BlobChunkView {
            digest: blob.digest,
            offset,
            total_size: blob.size,
            data: body.as_bytes()[from..to].to_vec(),
            last: to == body.len(),
        };
        drop(answer(&mut app, id, IntentReply::BlobChunk(chunk)));
    }
    let doc = Arc::new(crate::ui::parse_markdown(&body));
    let ready = SummaryMsg::Ready((session, ROOT), Some(doc));
    drop(app.update(Message::Summary(ready)));
    assert!(reads > 1);
    expect(
        &texts(&mut app, "summary-read"),
        &["•", client_present::KEPT_HEADING],
    );
    drop(app.update(toggle()));
    drop(app.update(toggle()));
    assert_eq!(recorder.take().len(), 1, "read again after closing");
}

#[test]
fn the_newest_response_knows_what_the_session_cost_with_its_summaries() {
    let (app, _) = at(&IN_USE);
    let session = app.active.unwrap();
    let prepared = &app.model.prepared[&session];
    // Two responses of $0.02 and the summary of $0.03.
    let cost = prepared.summaries().cost.as_deref().unwrap();
    assert!(cost.contains("$0.07"), "{cost}");
}
