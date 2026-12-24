//! The queue editor reads the whole message before it can save (D-63).
use crate::prelude::*;

use client_state::re_exports::BlobDigest;
use client_state::view::{
    BlobChunkView, BlobRefView, ClientEvent, ContentView, Intent, IntentFailure, IntentReply,
    IntentStatus, Mutation, QueueEntry, ReadRequest, WorkItemDetailView,
};
use iced::widget::text_editor;

use crate::app::{App, Message};
use crate::queue::QueueMsg;

use super::{act, item_id, show, target, three, with_queue};

pub(super) fn answer(app: &mut App, status: IntentStatus) {
    if let Some(id) = app.layers.queue_edit().unwrap().waiting() {
        drop(app.update(Message::Client(ClientEvent::Intent {
            id,
            status,
            action: None,
        })));
    } else {
        let target = app.layers.queue_edit().unwrap().target;
        let mut model = (*app.model).clone();
        let query = ReadRequest::GetWorkItem {
            session: target.session,
            item: target.item,
        };
        let result = match status {
            IntentStatus::Completed(reply) => Ok(reply),
            IntentStatus::Failed(failure) => Err(failure),
            other => panic!("expected terminal read outcome, got {other:?}"),
        };
        model.set_read(query, result);
        drop(app.update(Message::Snapshot(std::sync::Arc::new(model))));
    }
}

/// Item 2 of the shown queue, read at `revision` with `message`.
pub(super) fn detail(app: &App, revision: u32, message: ContentView) -> IntentStatus {
    let view = app.model.queue(app.active.unwrap()).unwrap();
    let QueueEntry::Item(row) = &view.lanes[0].entries[1] else {
        panic!("item 2 is shown");
    };
    let mut item = row.item.clone();
    item.revision = revision;
    IntentStatus::Completed(IntentReply::WorkItem(Box::new(WorkItemDetailView {
        item,
        message: Some(message),
        attempts: Vec::new(),
        linked: Vec::new(),
    })))
}

fn type_bang(app: &mut App) {
    let bang = text_editor::Action::Edit(text_editor::Edit::Insert('!'));
    act(app, QueueMsg::EditAction(bang));
}

fn saved(intents: Vec<Intent>) -> (u32, String) {
    match intents.as_slice() {
        [
            Intent::Mutate(Mutation::ReplaceQueueItem {
                expected_revision,
                markdown,
                ..
            }),
        ] => (*expected_revision, markdown.clone()),
        other => panic!("one replace, got {other:?}"),
    }
}

#[test]
fn edit_reads_the_whole_item_and_saves_against_the_read_revision() {
    let (mut app, recorder) = with_queue(three);
    let session = app.active.unwrap();
    let t = target(&app, 2);
    act(&mut app, QueueMsg::Edit(t));
    assert_eq!(
        recorder.take(),
        vec![Intent::Read(ReadRequest::GetWorkItem {
            session,
            item: item_id(2),
        })]
    );
    // Not loaded: typing and saving do nothing.
    type_bang(&mut app);
    act(&mut app, QueueMsg::SaveEdit);
    assert!(recorder.take().is_empty());
    assert!(
        app.layers
            .queue_edit()
            .unwrap()
            .content
            .text()
            .trim()
            .is_empty()
    );
    drop(app.view());

    let long = format!("{}end", "x".repeat(600));
    let status = detail(&app, 7, ContentView::Inline(long.clone()));
    answer(&mut app, status);
    // A newer revision arrives while editing; the edit stays against the read one.
    show(&mut app, three(session));
    type_bang(&mut app);
    drop(app.view());
    act(&mut app, QueueMsg::SaveEdit);
    assert_eq!(saved(recorder.take()), (7, format!("{long}!")));
    assert!(app.layers.queue_edit().unwrap().saving.is_some());
}

#[test]
fn a_blob_message_is_read_in_chunks_and_saved_whole() {
    let (mut app, recorder) = with_queue(three);
    let t = target(&app, 2);
    act(&mut app, QueueMsg::Edit(t));
    recorder.take();
    let text = "é".repeat(20_000).into_bytes();
    let blob = BlobRefView {
        digest: BlobDigest::of(&text),
        size: text.len() as u64,
        media_type: "text/markdown".into(),
    };
    let status = detail(
        &app,
        5,
        ContentView::Blob {
            blob,
            preview: "é".repeat(10),
        },
    );
    answer(&mut app, status);
    let mut offset = 0;
    while offset < text.len() {
        let sent = recorder.take();
        let [
            Intent::Read(ReadRequest::ReadBlob {
                offset: at, len, ..
            }),
        ] = sent.as_slice()
        else {
            panic!("one blob read, got {sent:?}");
        };
        assert_eq!(*at, offset as u64);
        assert!(*len <= 32 * 1024, "the demo's negotiated chunk");
        let end = (offset + *len as usize).min(text.len());
        let chunk = BlobChunkView {
            digest: BlobDigest::of(&text),
            offset: offset as u64,
            total_size: text.len() as u64,
            data: text[offset..end].to_vec(),
            last: end == text.len(),
        };
        answer(
            &mut app,
            IntentStatus::Completed(IntentReply::BlobChunk(chunk)),
        );
        offset = end;
    }
    assert!(app.layers.queue_edit().unwrap().ready());
    act(&mut app, QueueMsg::SaveEdit);
    let (revision, markdown) = saved(recorder.take());
    assert_eq!(revision, 5);
    assert_eq!(markdown.into_bytes(), text);
}

#[test]
fn a_missed_reply_ends_the_read_of_a_message() {
    let (mut app, recorder) = with_queue(three);
    let t = target(&app, 2);
    act(&mut app, QueueMsg::Edit(t));
    recorder.take();
    let blob = BlobRefView {
        digest: BlobDigest::of(b"text"),
        size: 4,
        media_type: "text/markdown".into(),
    };
    let preview = String::from("te");
    let status = detail(&app, 5, ContentView::Blob { blob, preview });
    answer(&mut app, status);
    assert!(app.layers.queue_edit().unwrap().waiting().is_some());
    drop(app.update(Message::EventsMissed));
    let editing = app.layers.queue_edit().unwrap();
    assert!(!editing.ready() && editing.waiting().is_none());
    let issue = editing.issue.as_ref().unwrap().text();
    assert!(
        issue.starts_with("The message could not be read"),
        "{issue}"
    );
}

#[test]
fn a_failed_read_is_shown_and_nothing_can_be_saved() {
    let (mut app, recorder) = with_queue(three);
    let t = target(&app, 2);
    act(&mut app, QueueMsg::Edit(t));
    recorder.take();
    answer(
        &mut app,
        IntentStatus::Failed(IntentFailure::MasterUnavailable),
    );
    let editing = app.layers.queue_edit().unwrap();
    assert!(!editing.ready() && editing.waiting().is_none());
    assert!(
        editing
            .issue
            .as_ref()
            .unwrap()
            .text()
            .starts_with("The message could not be read")
    );
    drop(app.view());
    type_bang(&mut app);
    act(&mut app, QueueMsg::SaveEdit);
    assert!(recorder.take().is_empty());
    act(&mut app, QueueMsg::DiscardEdit);
    assert!(app.layers.queue_edit().is_none());
}

#[test]
fn a_blob_that_fails_its_digest_is_refused() {
    let (mut app, recorder) = with_queue(three);
    let t = target(&app, 2);
    act(&mut app, QueueMsg::Edit(t));
    let text = b"queued text".to_vec();
    let blob = BlobRefView {
        digest: BlobDigest::of(b"other text!"),
        size: text.len() as u64,
        media_type: "text/markdown".into(),
    };
    let preview = String::new();
    let status = detail(&app, 5, ContentView::Blob { blob, preview });
    answer(&mut app, status);
    let chunk = BlobChunkView {
        digest: BlobDigest::of(b"other text!"),
        offset: 0,
        total_size: text.len() as u64,
        data: text,
        last: true,
    };
    answer(
        &mut app,
        IntentStatus::Completed(IntentReply::BlobChunk(chunk)),
    );
    assert!(!app.layers.queue_edit().unwrap().ready());
    recorder.take();
    act(&mut app, QueueMsg::SaveEdit);
    assert!(recorder.take().is_empty());
}

#[test]
fn an_empty_edit_is_not_sent_and_stays_open() {
    let (mut app, recorder) = with_queue(three);
    let t = target(&app, 2);
    act(&mut app, QueueMsg::Edit(t));
    let status = detail(&app, 5, ContentView::Inline("text".into()));
    answer(&mut app, status);
    recorder.take();
    app.layers.queue_edit_mut().unwrap().content = text_editor::Content::with_text("  \n");
    act(&mut app, QueueMsg::SaveEdit);
    assert!(recorder.take().is_empty());
    assert!(app.layers.queue_edit().is_some());
    assert!(app.feedback.is_empty(), "no card");
    app.workbench.focus(crate::dock::Pane::Queue);
    assert!(crate::tests::shows(&app, "The message is empty"));
}
