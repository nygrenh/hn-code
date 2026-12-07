//! Reading a queued item's whole message for editing, not its 512-byte preview.

use event_records::re_exports::BlobDigest;
use hn_code_client_state::ErrorKind;
use hn_code_client_state::view::{
    AttemptState, BlobChunkView, BlobRefView, BlobText, BlobTextStep, ContentView, Intent,
    IntentFailure, IntentReply, IntentStatus, MAX_BLOB_TEXT_BYTES, ReadRequest, WorkItemDetailView,
};
use protocol::{
    AttemptW, BlobChunk, BlobRefW, ClientBody, Delivery, End, ItemKind, ItemState, MessageContent,
    OpenEnum, ServerBody, TurnItem, TurnOverrides, UnixMillis, WireBytes, WireDigest,
    WorkItemDetail, WorkItemPayload,
};

use crate::common::{Harness, qsession, statuses};
use crate::fixtures::{item, item_id, request};

fn turn_payload(content: MessageContent) -> OpenEnum {
    WorkItemPayload::Turn(TurnItem {
        content,
        attachments: Vec::new(),
        overrides: TurnOverrides::default(),
        delivery: Delivery::NextTurn,
    })
    .to_open()
    .unwrap()
}

fn detail(payload: OpenEnum) -> ServerBody {
    ServerBody::WorkItemDetail(WorkItemDetail {
        item: item(1, 0, ItemState::QUEUED, 3),
        payload,
        attempts: Vec::new(),
        linked: Vec::new(),
    })
}

/// Sends `GetWorkItem` and answers it with `body`.
fn read_item(harness: &mut Harness, body: ServerBody) -> IntentStatus {
    let (id, effects) = harness.intent(Intent::Read(ReadRequest::GetWorkItem {
        session: qsession(),
        item: item_id(1),
    }));
    let (corr, sent) = request(&effects, |body| matches!(body, ClientBody::GetWorkItem(_)));
    let ClientBody::GetWorkItem(get) = sent else {
        panic!("matched above");
    };
    assert_eq!(
        (get.session_id, get.item_id),
        (*qsession().id(), item_id(1))
    );
    let effects = harness.reply(corr, body);
    let found = statuses(&effects, id);
    assert_eq!(found.len(), 1, "{found:?}");
    found[0].clone()
}

fn read_detail(harness: &mut Harness, body: ServerBody) -> WorkItemDetailView {
    match read_item(harness, body) {
        IntentStatus::Completed(IntentReply::WorkItem(detail)) => *detail,
        other => panic!("work item, got {other:?}"),
    }
}

fn blob_ref(text: &[u8]) -> BlobRefView {
    BlobRefView {
        digest: BlobDigest::of(text),
        size: text.len() as u64,
        media_type: String::from("text/markdown"),
    }
}

fn chunk(text: &[u8], offset: usize, len: usize) -> BlobChunkView {
    let end = (offset + len).min(text.len());
    BlobChunkView {
        digest: BlobDigest::of(text),
        offset: offset as u64,
        total_size: text.len() as u64,
        data: text[offset..end].to_vec(),
        last: end == text.len(),
    }
}

#[test]
fn an_inline_message_comes_back_whole_with_the_item_revision() {
    let mut harness = Harness::ready();
    let text = "x".repeat(4_000);
    let detail = read_detail(
        &mut harness,
        detail(turn_payload(MessageContent::Inline {
            markdown: text.clone(),
        })),
    );
    assert_eq!(detail.item.revision, 3, "edits are made against this");
    assert_eq!(detail.message, Some(ContentView::Inline(text)));
}

#[test]
fn a_long_message_is_read_through_its_blob_chunk_by_chunk() {
    let mut harness = Harness::ready();
    let text = "é".repeat(5_000).into_bytes();
    let blob = BlobRefW {
        digest: WireDigest::from_bytes(BlobDigest::of(&text).into_bytes()),
        size: text.len() as u64,
        media_type: String::from("text/markdown"),
    };
    let detail = read_detail(
        &mut harness,
        detail(turn_payload(MessageContent::Blob {
            blob,
            preview: String::from("é"),
        })),
    );
    let Some(ContentView::Blob { blob, .. }) = detail.message else {
        panic!("blob message, got {:?}", detail.message);
    };
    let mut reader = BlobText::new(qsession(), blob, 4_096).unwrap();
    let mut step = reader.start().unwrap();
    let mut reads = 0;
    let text = loop {
        let read = match step {
            BlobTextStep::Done(text) => break text,
            BlobTextStep::Read(read) => read,
            other => panic!("unexpected step {other:?}"),
        };
        reads += 1;
        let ReadRequest::ReadBlob { offset, len, .. } = read else {
            panic!("a blob read, got {read:?}");
        };
        let (id, effects) = harness.intent(Intent::Read(read));
        let (corr, _) = request(&effects, |body| matches!(body, ClientBody::ReadBlob(_)));
        let start = usize::try_from(offset).unwrap();
        let end = (start + len as usize).min(text.len());
        let effects = harness.reply(
            corr,
            ServerBody::BlobChunk(BlobChunk {
                digest: WireDigest::from_bytes(BlobDigest::of(&text).into_bytes()),
                offset,
                total_size: text.len() as u64,
                data: WireBytes::new(text[start..end].to_vec()),
                end: if end == text.len() {
                    End::Eof
                } else {
                    End::More
                },
            }),
        );
        let [IntentStatus::Completed(IntentReply::BlobChunk(chunk))] =
            statuses(&effects, id).as_slice()
        else {
            panic!("a chunk");
        };
        step = reader.push(chunk.clone()).unwrap();
    };
    assert_eq!(text, "é".repeat(5_000));
    assert_eq!(reads, 3, "10 000 bytes in 4 KiB reads");
}

fn attempt(number: u16, started: i64, finished: Option<i64>) -> AttemptW {
    AttemptW {
        attempt: number,
        started_at_ms: UnixMillis(started),
        finished_at_ms: finished.map(UnixMillis),
        state: if finished.is_some() {
            protocol::AttemptState::FINISHED
        } else {
            protocol::AttemptState::STARTED
        },
    }
}

fn with_history(attempts: Vec<AttemptW>, linked: Vec<id_base::ItemId>) -> ServerBody {
    ServerBody::WorkItemDetail(WorkItemDetail {
        item: item(1, 0, ItemState::QUEUED, 3),
        payload: turn_payload(MessageContent::Inline {
            markdown: String::from("hi"),
        }),
        attempts,
        linked,
    })
}

#[test]
fn attempts_and_linked_retries_come_through_in_order() {
    let mut harness = Harness::ready();
    let detail = read_detail(
        &mut harness,
        with_history(
            vec![attempt(1, 1_000, Some(2_000)), attempt(2, 3_000, None)],
            vec![item_id(7), item_id(8)],
        ),
    );
    let summary: Vec<_> = detail
        .attempts
        .iter()
        .map(|attempt| {
            (
                attempt.attempt,
                attempt.started_at.unix_millis(),
                attempt.finished_at.map(|at| at.unix_millis()),
                attempt.state,
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (1, 1_000, Some(2_000), AttemptState::Finished),
            (2, 3_000, None, AttemptState::Started),
        ]
    );
    assert_eq!(detail.linked, [item_id(7), item_id(8)]);
}

#[test]
fn an_unknown_attempt_state_is_kept_not_refused() {
    let mut harness = Harness::ready();
    let mut odd = attempt(1, 1_000, None);
    odd.state = protocol::AttemptState::new(99);
    let detail = read_detail(&mut harness, with_history(vec![odd], Vec::new()));
    assert_eq!(detail.attempts[0].state, AttemptState::Unknown(99));
}

#[test]
fn an_attempt_time_out_of_range_is_a_malformed_reply() {
    for bad in [
        attempt(1, i64::MAX, None),
        attempt(1, 1_000, Some(i64::MAX)),
    ] {
        let mut harness = Harness::ready();
        let status = read_item(&mut harness, with_history(vec![bad], Vec::new()));
        assert!(
            matches!(
                status,
                IntentStatus::Failed(IntentFailure::MalformedResponse)
            ),
            "{status:?}"
        );
    }
}

#[test]
fn kinds_without_a_message_answer_none() {
    let mut harness = Harness::ready();
    let mut body = item(1, 0, ItemState::QUEUED, 1);
    body.kind = ItemKind::GENERATE_TITLE;
    let detail = read_detail(
        &mut harness,
        ServerBody::WorkItemDetail(WorkItemDetail {
            item: body,
            payload: WorkItemPayload::GenerateTitle.to_open().unwrap(),
            attempts: Vec::new(),
            linked: Vec::new(),
        }),
    );
    assert_eq!(detail.message, None);
}

#[test]
fn a_payload_of_another_kind_than_the_item_is_a_malformed_reply() {
    let mut harness = Harness::ready();
    let status = read_item(
        &mut harness,
        detail(WorkItemPayload::GenerateTitle.to_open().unwrap()),
    );
    assert!(
        matches!(
            status,
            IntentStatus::Failed(IntentFailure::MalformedResponse)
        ),
        "{status:?}"
    );
}

#[test]
fn reading_while_disconnected_fails_without_sending() {
    let mut harness = Harness::new();
    harness.add_master(None);
    let (id, effects) = harness.intent(Intent::Read(ReadRequest::GetWorkItem {
        session: qsession(),
        item: item_id(1),
    }));
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::NotConnected)]
    );
}

fn invalid_field(error: &hn_code_client_state::Error) -> &'static str {
    let ErrorKind::Invalid { field } = error.kind() else {
        panic!("invalid, got {error:?}");
    };
    field
}

#[test]
fn blob_text_refuses_oversized_blobs_and_a_zero_chunk_length() {
    let mut huge = blob_ref(b"x");
    huge.size = MAX_BLOB_TEXT_BYTES + 1;
    let error = BlobText::new(qsession(), huge, 4_096).unwrap_err();
    assert_eq!(invalid_field(&error), "size");
    let error = BlobText::new(qsession(), blob_ref(b"x"), 0).unwrap_err();
    assert_eq!(invalid_field(&error), "chunk_len");
}

#[test]
fn blob_text_of_an_empty_blob_is_done_at_once() {
    let mut reader = BlobText::new(qsession(), blob_ref(b""), 16).unwrap();
    assert_eq!(reader.start().unwrap(), BlobTextStep::Done(String::new()));
}

#[test]
fn blob_text_refuses_chunks_that_do_not_continue_the_blob() {
    let text = b"hello world";
    let other = b"other world";
    let cases: [(&str, BlobChunkView); 6] = [
        ("another blob", chunk(other, 0, 4)),
        ("wrong offset", chunk(text, 1, 4)),
        (
            "past the size",
            BlobChunkView {
                data: b"hello world!".to_vec(),
                ..chunk(text, 0, 11)
            },
        ),
        (
            "last too early",
            BlobChunkView {
                last: true,
                ..chunk(text, 0, 4)
            },
        ),
        (
            "not last at the end",
            BlobChunkView {
                last: false,
                ..chunk(text, 0, 11)
            },
        ),
        ("empty before the end", chunk(text, 0, 0)),
    ];
    for (why, bad) in cases {
        let mut reader = BlobText::new(qsession(), blob_ref(text), 4).unwrap();
        reader.start().unwrap();
        let error = reader.push(bad).unwrap_err();
        assert_eq!(invalid_field(&error), "chunk", "{why}");
    }
}

#[test]
fn blob_text_checks_the_digest_and_utf8_of_the_whole_blob() {
    let text = b"hello";
    let mut reader = BlobText::new(qsession(), blob_ref(text), 16).unwrap();
    reader.start().unwrap();
    let forged = BlobChunkView {
        data: b"jello".to_vec(),
        ..chunk(text, 0, 5)
    };
    assert_eq!(invalid_field(&reader.push(forged).unwrap_err()), "digest");

    let bytes = [0xff, 0xfe];
    let mut reader = BlobText::new(qsession(), blob_ref(&bytes), 16).unwrap();
    reader.start().unwrap();
    let error = reader.push(chunk(&bytes, 0, 2)).unwrap_err();
    assert_eq!(invalid_field(&error), "utf8");
}
