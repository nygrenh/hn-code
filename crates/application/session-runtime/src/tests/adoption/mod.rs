//! Upload adoption (S3-3 §7.3): an enqueue or replacement naming a finished upload
//! registers it in the same commit, and the turn's model request carries its full text.
use crate::prelude::*;

use agent::ChatMessage;
use blobs::{BlobStore, PutExpect};
use session::re_exports::{BlobDigest, BlobRef, MediaType};
use tokio::time::timeout;
use work_queue::{
    ContentPreview, Delivery, EditCommand, EnqueueCommand, ItemPayload, ItemRevision, ItemState,
    Lane, MessageContent, TurnMessage, TurnOverrides, TurnPayload,
};

use super::{
    edits::{blocked, try_edit},
    fixtures::{Harness, WAIT, config, device, hanging_round, idempotency_key, text_round},
};
use crate::{EnqueueRequest, ErrorKind, RuntimeEntity};

fn long_text(size: usize) -> String {
    "abcdefghijklmnopqrstuvwxyz \n"
        .chars()
        .cycle()
        .take(size)
        .collect()
}

/// Publishes `body` in the session's blob store, as a finished upload does.
async fn publish(harness: &Harness, body: &str) -> BlobRef {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let path = dir.path().join("upload");
    std::fs::write(&path, body).expect("write upload");
    let info = timeout(
        WAIT,
        harness
            .blob_store()
            .put_file(path, PutExpect::up_to(64 * 1024 * 1024)),
    )
    .await
    .expect("put in time")
    .expect("put");
    BlobRef {
        digest: info.digest(),
        size: info.size(),
        media_type: MediaType::new("text/markdown").expect("media type"),
    }
}

fn blob_payload(digest: BlobDigest, len: u64) -> ItemPayload {
    let content = MessageContent::blob(
        digest,
        ContentPreview::new("the preview").expect("preview"),
        len,
        work_queue::UploadMediaType::new("text/markdown").expect("media type"),
    )
    .expect("content");
    ItemPayload::Turn(TurnPayload::Turn(
        TurnMessage::new(content, Vec::new()).expect("message"),
    ))
}

pub(super) fn blob_turn(digest: BlobDigest, len: u64) -> EnqueueCommand {
    EnqueueCommand::new(
        Lane::Turn,
        blob_payload(digest, len),
        TurnOverrides::default(),
        Delivery::NextTurn,
    )
    .expect("command")
}

pub(super) async fn try_enqueue(
    handle: &crate::SessionHandle,
    command: EnqueueCommand,
    uploads: Vec<BlobRef>,
) -> Result<crate::Enqueued, Error> {
    timeout(
        WAIT,
        handle.enqueue(EnqueueRequest {
            command,
            by: device(),
            key: idempotency_key(),
            uploads,
        }),
    )
    .await
    .expect("enqueue in time")
}

fn user_texts(harness: &Harness) -> Vec<String> {
    harness
        .provider
        .requests
        .lock()
        .expect("lock")
        .iter()
        .flat_map(|request| request.messages().to_vec())
        .filter_map(|message| match message {
            ChatMessage::User { text } => Some(text),
            _ => None,
        })
        .collect()
}

fn not_found_blob(error: &Error) {
    assert_eq!(
        error.kind(),
        ErrorKind::NotFound {
            entity: RuntimeEntity::Blob
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_enqueue_adopts_a_finished_upload_and_the_model_reads_its_full_text() {
    let mut harness = Harness::new(vec![text_round("read it")], config(|_| {})).await;
    let body = long_text(150 * 1024);
    let blob = publish(&harness, &body).await;
    let (handle, _exit) = harness.start().await;
    let enqueued = try_enqueue(
        &handle,
        blob_turn(blob.digest, blob.size),
        vec![blob.clone()],
    )
    .await
    .expect("adopted");
    harness
        .wait_item(enqueued.item.id(), ItemState::is_terminal)
        .await;
    let texts = user_texts(&harness);
    assert_eq!(texts.len(), 1);
    assert!(texts[0].starts_with("[Note from the system: the mode"));
    assert!(texts[0].ends_with(&format!("]\n\n{body}")));
    let row = harness
        .reader()
        .await
        .blob(blob.digest)
        .await
        .expect("blob read");
    assert_eq!(
        row,
        Some(BlobRef {
            media_type: MediaType::new("application/octet-stream").expect("media type"),
            ..blob.clone()
        }),
        "the commit registered the upload"
    );

    // After a restart the row is still there: the digest needs no upload any more.
    harness.crash().await;
    let (handle, _exit) = harness.start().await;
    try_enqueue(&handle, blob_turn(blob.digest, blob.size), Vec::new())
        .await
        .expect("registered blob");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_blob_neither_registered_nor_uploaded_is_not_found() {
    let mut harness = Harness::new(vec![text_round("never")], config(|_| {})).await;
    let blob = publish(&harness, "unclaimed text").await;
    let (handle, _exit) = harness.start().await;
    let error = try_enqueue(&handle, blob_turn(blob.digest, blob.size), Vec::new())
        .await
        .expect_err("not adopted");
    not_found_blob(&error);
    let row = harness
        .reader()
        .await
        .blob(blob.digest)
        .await
        .expect("read");
    assert_eq!(row, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upload_of_another_size_is_not_adopted() {
    let mut harness = Harness::new(vec![text_round("never")], config(|_| {})).await;
    let blob = publish(&harness, "sized text").await;
    let (handle, _exit) = harness.start().await;
    let error = try_enqueue(
        &handle,
        blob_turn(blob.digest, blob.size + 1),
        vec![blob.clone()],
    )
    .await
    .expect_err("size differs");
    not_found_blob(&error);
    let row = harness
        .reader()
        .await
        .blob(blob.digest)
        .await
        .expect("read");
    assert_eq!(row, None, "nothing was registered");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_adopts_a_finished_upload() {
    let mut harness = Harness::new(
        vec![hanging_round(&["held"]), text_round("reply")],
        config(|_| {}),
    )
    .await;
    let blob = publish(&harness, "replacement text").await;
    let (handle, _running, items) = blocked(&mut harness, ["first draft"]).await;
    let command = EditCommand::Replace {
        item: items[0],
        expected: ItemRevision::INITIAL,
        payload: blob_payload(blob.digest, blob.size),
    };
    let refused = try_edit(&handle, command.clone(), idempotency_key())
        .await
        .expect_err("no upload named");
    not_found_blob(&refused);
    let edited = timeout(
        WAIT,
        handle.edit(crate::EditRequest {
            command,
            by: device(),
            key: idempotency_key(),
            uploads: vec![blob.clone()],
        }),
    )
    .await
    .expect("edit in time")
    .expect("adopted");
    assert_eq!(edited.item.revision().get(), 2);
    let row = harness
        .reader()
        .await
        .blob(blob.digest)
        .await
        .expect("read");
    assert_eq!(
        row,
        Some(BlobRef {
            media_type: MediaType::new("application/octet-stream").expect("media type"),
            ..blob
        })
    );
}
