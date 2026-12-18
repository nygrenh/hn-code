//! The editor reads at the negotiated chunk limit and shows attempts and retries.
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{BlobDigest, ItemId, Timestamp};
use client_state::view::{
    AttemptState, AttemptView, BlobChunkView, BlobRefView, ContentView, Intent, IntentReply,
    IntentStatus, ReadRequest,
};

use crate::app::{App, Message};
use crate::queue::{EDIT_UNAVAILABLE, QueueMsg, attempt_line, linked_line};

use super::edit::{answer, detail};
use super::{act, target, three, with_queue};

/// Sets the active master's negotiated chunk limit.
fn negotiate(app: &mut App, chunk: Option<u32>) {
    let mut model = (*app.model).clone();
    let master = app.active.unwrap().master();
    for row in model.masters.iter_mut().filter(|m| m.id == master) {
        row.max_blob_chunk = chunk;
    }
    drop(app.update(Message::Snapshot(Arc::new(model))));
}

fn at(ms: i64) -> Timestamp {
    Timestamp::from_unix_millis(ms).unwrap()
}

#[test]
fn a_blob_is_read_at_the_negotiated_chunk_limit() {
    let (mut app, recorder) = with_queue(three);
    negotiate(&mut app, Some(1000));
    let t = target(&app, 2);
    act(&mut app, QueueMsg::Edit(t));
    recorder.take();
    let text = "a".repeat(2_500).into_bytes();
    let blob = BlobRefView {
        digest: BlobDigest::of(&text),
        size: text.len() as u64,
        media_type: "text/markdown".into(),
    };
    let preview = String::new();
    let status = detail(&app, 5, ContentView::Blob { blob, preview });
    answer(&mut app, status);
    let mut lens = Vec::new();
    let mut offset = 0;
    while offset < text.len() {
        let sent = recorder.take();
        let [Intent::Read(ReadRequest::ReadBlob { len, .. })] = sent.as_slice() else {
            panic!("one blob read, got {sent:?}");
        };
        lens.push(*len);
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
    assert!(lens.iter().all(|len| *len <= 1000), "{lens:?}");
    assert_eq!(lens.len(), 3);
    assert!(app.layers.queue_edit().unwrap().ready());
}

#[test]
fn edit_is_unavailable_until_the_chunk_limit_is_negotiated() {
    let (mut app, recorder) = with_queue(three);
    negotiate(&mut app, None);
    assert_eq!(app.edit_chunk(app.active.unwrap()), None);
    let t = target(&app, 2);
    act(
        &mut app,
        QueueMsg::Select(client_state::view::Q::new(t.session.master(), t.item)),
    );
    drop(app.view());
    act(&mut app, QueueMsg::Edit(t));
    assert!(recorder.take().is_empty());
    assert!(app.layers.queue_edit().is_none());
    assert!(app.feedback.is_empty(), "no card");
    app.workbench.focus(crate::dock::Pane::Queue);
    assert!(
        crate::tests::shows(&app, "Edit"),
        "the button stays, disabled"
    );

    // A zero limit is no limit to read with either.
    negotiate(&mut app, Some(0));
    act(&mut app, QueueMsg::Edit(t));
    assert!(recorder.take().is_empty());
}

#[test]
fn the_read_shows_attempts_and_retries() {
    let (mut app, _recorder) = with_queue(three);
    let t = target(&app, 2);
    act(&mut app, QueueMsg::Edit(t));
    let IntentStatus::Completed(IntentReply::WorkItem(mut read)) =
        detail(&app, 5, ContentView::Inline("text".into()))
    else {
        panic!("a work item");
    };
    let done = AttemptView {
        attempt: 1,
        started_at: at(1_000),
        finished_at: Some(at(2_000)),
        state: AttemptState::Finished,
    };
    let running = AttemptView {
        attempt: 2,
        started_at: at(3_000),
        finished_at: None,
        state: AttemptState::Started,
    };
    read.attempts = vec![done, running];
    read.linked = vec![ItemId::from_bytes([0xab; 16])];
    answer(
        &mut app,
        IntentStatus::Completed(IntentReply::WorkItem(read)),
    );
    let editing = app.layers.queue_edit().unwrap();
    assert_eq!(editing.attempts, vec![done, running]);
    assert_eq!(
        attempt_line(&done),
        format!(
            "Attempt 1 · started {} · finished {} · finished",
            at(1_000),
            at(2_000)
        )
    );
    assert!(attempt_line(&running).contains("· running ·"));
    let linked = linked_line(&editing.linked).unwrap();
    assert!(linked.starts_with("Retried as ") && linked.len() == "Retried as ".len() + 8);
    assert_eq!(linked_line(&[]), None);
    drop(app.view());
}
