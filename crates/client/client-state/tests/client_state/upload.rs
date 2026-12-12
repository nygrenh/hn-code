//! Long messages go as staged uploads (S3-2 §3.9, S4 R-14).

use std::time::Duration;

use event_records::re_exports::BlobDigest;
use hn_code_client_state::TransportEvent;
use hn_code_client_state::view::{
    Delivery, IntentFailure, IntentStatus, Mutation, SendPreview, TurnOverrides, UploadProgress,
};
use id_base::UploadId;
use protocol::{
    BlobRefW, BlobStored, ClientBody, Corr, ErrorDetail, InvalidRequestReason, MAX_PREVIEW,
    MessageContent, NotFoundEntity, PreconditionCurrent, Present, PutBlobAck, PutBlobReady,
    ServerBody, WireCodec, WireDigest,
};

use crate::common::{Harness, master, qsession, statuses};
use crate::fixtures::{precondition, request, rpc_error};

const UPLOAD: UploadId = UploadId::from_bytes([60; 16]);

fn send(markdown: String) -> Mutation {
    Mutation::SendTurn {
        session: qsession(),
        markdown,
        overrides: TurnOverrides::default(),
        delivery: Delivery::NextTurn,
    }
}

fn ready(received: u64, present: Present) -> ServerBody {
    ServerBody::PutBlobReady(PutBlobReady {
        upload_id: UPLOAD,
        received,
        already_present: present,
    })
}

fn ack(received: u64) -> ServerBody {
    ServerBody::PutBlobAck(PutBlobAck {
        upload_id: UPLOAD,
        received,
    })
}

fn stored(text: &str) -> ServerBody {
    ServerBody::BlobStored(BlobStored {
        blob: blob_of(text),
    })
}

fn blob_of(text: &str) -> BlobRefW {
    BlobRefW {
        digest: WireDigest::from_bytes(BlobDigest::of(text.as_bytes()).into_bytes()),
        size: text.len() as u64,
        media_type: String::from("text/markdown"),
    }
}

fn is_begin(body: &ClientBody) -> bool {
    matches!(body, ClientBody::PutBlobBegin(_))
}

fn is_chunk(body: &ClientBody) -> bool {
    matches!(body, ClientBody::PutBlobChunk(_))
}

fn is_turn(body: &ClientBody) -> bool {
    matches!(body, ClientBody::EnqueueTurn(_))
}

/// Runs the chunk loop until Finish, answering each chunk with its ack.
fn upload_chunks(
    harness: &mut Harness,
    mut effects: Vec<hn_code_client_state::Effect>,
) -> (Corr, Vec<u8>) {
    let mut received = Vec::new();
    loop {
        let (corr, body) = request(&effects, |body| {
            is_chunk(body) || matches!(body, ClientBody::PutBlobFinish(_))
        });
        match body {
            ClientBody::PutBlobChunk(chunk) => {
                assert_eq!(chunk.offset, received.len() as u64, "chunks follow the ack");
                received.extend_from_slice(chunk.data.as_slice());
                let total = received.len() as u64;
                effects = harness.reply(corr, ack(total));
            }
            _ => return (corr, received),
        }
    }
}

#[test]
fn long_message_uploads_in_chunks_then_sends_the_blob_with_a_safe_preview() {
    let mut harness = Harness::new();
    harness.add_master(None);
    let text = "é".repeat(60_000);
    let (id, effects) = harness.mutate(send(text.clone()));
    assert_eq!(statuses(&effects, id), [&IntentStatus::Queued]);
    assert!(matches!(
        harness.state.outbox(master())[0].send_preview,
        Some(SendPreview::Unsent(_))
    ));
    let effects = harness.connect_ready();
    assert_eq!(
        harness.state.outbox(master())[0].send_preview,
        Some(SendPreview::StatusOnly)
    );
    let (corr, body) = request(&effects, is_begin);
    let ClientBody::PutBlobBegin(begin) = body else {
        panic!("matched above");
    };
    assert_eq!(begin.size, text.len() as u64);
    assert_eq!(begin.digest, blob_of(&text).digest);
    assert_eq!(begin.session_id, *qsession().id());
    let effects = harness.reply(corr, ready(0, Present::No));
    assert!(harness.state.outbox(master())[0].upload.is_some());
    assert_eq!(
        harness.state.outbox(master())[0].send_preview,
        Some(SendPreview::StatusOnly)
    );
    let (corr, received) = upload_chunks(&mut harness, effects);
    assert_eq!(received, text.as_bytes());
    let effects = harness.reply(corr, stored(&text));
    let (_, body) = request(&effects, is_turn);
    let ClientBody::EnqueueTurn(turn) = body else {
        panic!("matched above");
    };
    let MessageContent::Blob { blob, preview } = &turn.item.content else {
        panic!("blob content");
    };
    assert_eq!(*blob, blob_of(&text));
    assert!(preview.len() <= MAX_PREVIEW && text.starts_with(preview.as_str()));
    assert!(
        preview.len() > MAX_PREVIEW - 4,
        "the preview fills its budget"
    );
}

#[test]
fn escape_heavy_text_uploads_in_json_but_goes_inline_in_postcard() {
    let text = "\u{1}".repeat(24 * 1024);
    let mut json = Harness::ready_with_codec(WireCodec::Json);
    let (_, effects) = json.mutate(send(text.clone()));
    request(&effects, is_begin);

    let mut postcard = Harness::ready_with_codec(WireCodec::Postcard);
    let (_, effects) = postcard.mutate(send(text.clone()));
    let (_, body) = request(&effects, is_turn);
    let ClientBody::EnqueueTurn(turn) = body else {
        panic!("matched above");
    };
    assert!(matches!(&turn.item.content, MessageContent::Inline { markdown } if *markdown == text));
}

#[test]
fn already_present_blob_skips_the_chunks() {
    let mut harness = Harness::ready();
    let text = "x".repeat(40_000);
    let (_, effects) = harness.mutate(send(text.clone()));
    let (corr, _) = request(&effects, is_begin);
    let effects = harness.reply(corr, ready(0, Present::Yes));
    let (_, body) = request(&effects, is_turn);
    assert!(matches!(body, ClientBody::EnqueueTurn(turn)
        if matches!(&turn.item.content, MessageContent::Blob { blob, .. } if *blob == blob_of(&text))));
}

#[test]
fn wrong_offset_resumes_from_the_offset_the_master_holds() {
    let mut harness = Harness::ready();
    let text = "y".repeat(120_000);
    let (_, effects) = harness.mutate(send(text.clone()));
    let (corr, _) = request(&effects, is_begin);
    let effects = harness.reply(corr, ready(0, Present::No));
    let (corr, _) = request(&effects, is_chunk);
    let effects = harness.reply(
        corr,
        precondition(&PreconditionCurrent::UploadOffset(1_000)),
    );
    let (_, body) = request(&effects, is_chunk);
    let ClientBody::PutBlobChunk(chunk) = body else {
        panic!("matched above");
    };
    assert_eq!(chunk.offset, 1_000);
    assert_eq!(
        chunk.data.as_slice(),
        &text.as_bytes()[1_000..1_000 + chunk.data.len()]
    );
}

#[test]
fn digest_mismatch_fails_the_change() {
    let mut harness = Harness::ready();
    let text = "z".repeat(30_000);
    let (id, effects) = harness.mutate(send(text));
    let (corr, _) = request(&effects, is_begin);
    let effects = harness.reply(corr, ready(30_000, Present::No));
    let (corr, _) = request(&effects, |body| {
        matches!(body, ClientBody::PutBlobFinish(_))
    });
    let effects = harness.reply(
        corr,
        rpc_error(&ErrorDetail::InvalidRequest {
            field: String::from("digest"),
            reason: InvalidRequestReason::MALFORMED,
        }),
    );
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::UploadFailed)]
    );
    assert!(harness.state.outbox(master()).is_empty());
}

#[test]
fn stored_blob_of_other_bytes_fails_the_change() {
    let mut harness = Harness::ready();
    let text = "w".repeat(30_000);
    let (id, effects) = harness.mutate(send(text));
    let (corr, _) = request(&effects, is_begin);
    let effects = harness.reply(corr, ready(30_000, Present::No));
    let (corr, _) = request(&effects, |body| {
        matches!(body, ClientBody::PutBlobFinish(_))
    });
    let effects = harness.reply(corr, stored("something else"));
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::UploadFailed)]
    );
}

#[test]
fn expired_upload_starts_over_with_a_fresh_key() {
    let mut harness = Harness::ready();
    let (_, effects) = harness.mutate(send("v".repeat(70_000)));
    let (corr, first) = request(&effects, is_begin);
    let ClientBody::PutBlobBegin(first) = first else {
        panic!("matched above");
    };
    let effects = harness.reply(corr, ready(0, Present::No));
    let (corr, _) = request(&effects, is_chunk);
    let effects = harness.reply(
        corr,
        rpc_error(&ErrorDetail::NotFound {
            entity: NotFoundEntity::UPLOAD,
        }),
    );
    let (_, again) = request(&effects, is_begin);
    let ClientBody::PutBlobBegin(again) = again else {
        panic!("matched above");
    };
    assert_ne!(again.idempotency_key, first.idempotency_key);
    assert_eq!(again.digest, first.digest);
}

#[test]
fn reconnect_resumes_with_the_same_begin_key_from_the_received_offset() {
    let mut harness = Harness::ready();
    let text = "u".repeat(100_000);
    let (id, effects) = harness.mutate(send(text.clone()));
    let (corr, first) = request(&effects, is_begin);
    let ClientBody::PutBlobBegin(first) = first else {
        panic!("matched above");
    };
    let effects = harness.reply(corr, ready(0, Present::No));
    let (corr, _) = request(&effects, is_chunk);
    harness.reply(corr, ack(40_000));
    let effects = harness.transport(TransportEvent::Closed);
    assert_eq!(statuses(&effects, id), [&IntentStatus::Uncertain]);
    harness.advance(Duration::from_secs(60));
    let effects = harness.connect_ready();
    let (corr, again) = request(&effects, is_begin);
    assert!(
        matches!(again, ClientBody::PutBlobBegin(again) if again.idempotency_key == first.idempotency_key)
    );
    let effects = harness.reply(corr, ready(40_000, Present::No));
    assert_eq!(
        harness.state.outbox(master())[0].upload,
        Some(UploadProgress {
            received: 40_000,
            total: 100_000
        })
    );
    let (_, body) = request(&effects, is_chunk);
    assert!(matches!(body, ClientBody::PutBlobChunk(chunk) if chunk.offset == 40_000));
}

#[test]
fn text_over_the_upload_limit_is_refused_locally() {
    let mut harness = Harness::ready();
    let too_long = "t".repeat(64 * 1024 * 1024 + 1);
    let (id, effects) = harness.mutate(send(too_long));
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::InvalidRequest {
            field: String::from("markdown")
        })]
    );
}

#[test]
fn edit_and_resend_and_replace_upload_long_text_too() {
    let mutations = [
        Mutation::EditAndResend {
            session: qsession(),
            turn: crate::common::TURN,
            markdown: "a".repeat(30_000),
            overrides: TurnOverrides::default(),
        },
        Mutation::ReplaceQueueItem {
            session: qsession(),
            item: crate::fixtures::item_id(1),
            expected_revision: 1,
            markdown: "b".repeat(30_000),
        },
    ];
    for mutation in mutations {
        let mut harness = Harness::ready();
        let (_, effects) = harness.mutate(mutation);
        let (corr, _) = request(&effects, is_begin);
        let effects = harness.reply(corr, ready(0, Present::Yes));
        let (_, body) = request(&effects, |body| {
            matches!(
                body,
                ClientBody::EnqueueEditAndResend(_) | ClientBody::ReplaceQueueItem(_)
            )
        });
        let content = match body {
            ClientBody::EnqueueEditAndResend(body) => &body.item.content,
            ClientBody::ReplaceQueueItem(body) => &body.content,
            _ => panic!("matched above"),
        };
        assert!(matches!(content, MessageContent::Blob { .. }));
    }
}
