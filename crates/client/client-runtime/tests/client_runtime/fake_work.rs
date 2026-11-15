//! The fake master's queue feed, staged uploads and turn enqueues.

use std::sync::Mutex;

use client_state::re_exports::BlobDigest;
use id_base::{ItemId, UploadId};
use protocol::{
    BlobRefW, BlobStored, ClientBody, Corr, Enqueued, ErrorDetail, ItemKind, ItemState, ItemStateW,
    LaneKind, LaneW, Live, MessageContent, Page, PreconditionCurrent, Present, PutBlobAck,
    PutBlobReady, QueueCursor, QueueSnapshotPage, ServerBody, SubHead, SubId, Subscribed,
    UnixMillis, WireActor, WireError, WorkItemSummary,
};

/// The queue cursor the fake hands out with its snapshot.
pub(crate) const QUEUE_CURSOR: u64 = 40;
/// The item the fake's queue snapshot holds.
pub(crate) const QUEUED: ItemId = ItemId::from_bytes([70; 16]);
const UPLOAD: UploadId = UploadId::from_bytes([71; 16]);

/// Bytes of the one staged upload and the message the last enqueue carried.
#[derive(Default)]
pub(crate) struct Work {
    staged: Mutex<Vec<u8>>,
    /// The text of the last enqueued turn, read back from its blob when it has one.
    pub(crate) last_turn: Mutex<Option<String>>,
}

fn summary(item: ItemId, preview: String) -> WorkItemSummary {
    WorkItemSummary {
        item_id: item,
        lane: LaneW {
            kind: LaneKind::TURN,
            key: None,
        },
        kind: ItemKind::TURN,
        position: 100,
        state: ItemStateW {
            state: ItemState::QUEUED,
            outcome: None,
        },
        revision: 1,
        delivery: Some(protocol::Delivery::NextTurn),
        overrides: Some(protocol::TurnOverrides::default()),
        preview,
        turn_id: None,
        retry_of: None,
        target: None,
        submitted_by: WireActor::Master,
        submitted_at_ms: UnixMillis(1),
        last_edited_by: None,
        updated_at_ms: UnixMillis(1),
        ext: Vec::new(),
    }
}

fn error(detail: &ErrorDetail) -> ServerBody {
    ServerBody::WireError(WireError::new(detail, "refused", None).unwrap())
}

/// Replies to queue and upload kinds; `None` for any other kind.
pub(crate) fn respond(
    work: &Work,
    (corr, sub): (Corr, SubId),
    body: &ClientBody,
) -> Option<Vec<(Corr, SubId, ServerBody)>> {
    let reply = |body| vec![(corr, SubId(0), body)];
    Some(match body {
        ClientBody::SubscribeQueue(_) => vec![
            (
                corr,
                SubId(0),
                ServerBody::Subscribed(Subscribed {
                    head: SubHead::Queue {
                        head_change_seq: QUEUE_CURSOR,
                    },
                }),
            ),
            (
                Corr(0),
                sub,
                ServerBody::QueueSnapshotPage(QueueSnapshotPage {
                    page: Page::Last,
                    items: vec![summary(QUEUED, String::from("queued"))],
                    cursor: QueueCursor {
                        change_seq: QUEUE_CURSOR,
                    },
                }),
            ),
            (
                Corr(0),
                sub,
                ServerBody::Live(Live {
                    next: QUEUE_CURSOR + 1,
                }),
            ),
        ],
        ClientBody::PutBlobBegin(_) => {
            work.staged.lock().unwrap().clear();
            reply(ServerBody::PutBlobReady(PutBlobReady {
                upload_id: UPLOAD,
                received: 0,
                already_present: Present::No,
            }))
        }
        ClientBody::PutBlobChunk(chunk) => {
            let mut staged = work.staged.lock().unwrap();
            let received = staged.len() as u64;
            if chunk.offset != received {
                let current = PreconditionCurrent::UploadOffset(received)
                    .to_open()
                    .unwrap();
                return Some(reply(error(&ErrorDetail::PreconditionFailed { current })));
            }
            staged.extend_from_slice(chunk.data.as_slice());
            reply(ServerBody::PutBlobAck(PutBlobAck {
                upload_id: UPLOAD,
                received: staged.len() as u64,
            }))
        }
        ClientBody::PutBlobFinish(_) => {
            let staged = work.staged.lock().unwrap();
            reply(ServerBody::BlobStored(BlobStored {
                blob: BlobRefW {
                    digest: protocol::WireDigest::from_bytes(BlobDigest::of(&staged).into_bytes()),
                    size: staged.len() as u64,
                    media_type: String::from("text/markdown"),
                },
            }))
        }
        ClientBody::EnqueueTurn(turn) => {
            let text = match &turn.item.content {
                MessageContent::Inline { markdown } => markdown.clone(),
                MessageContent::Blob { blob, .. } => {
                    let staged = work.staged.lock().unwrap();
                    assert_eq!(blob.size, staged.len() as u64);
                    String::from_utf8(staged.clone()).unwrap()
                }
            };
            *work.last_turn.lock().unwrap() = Some(text);
            reply(ServerBody::Enqueued(Enqueued {
                item: summary(ItemId::from_bytes([72; 16]), String::from("sent")),
                queue_change_seq: QUEUE_CURSOR + 1,
                replayed: protocol::Replayed::No,
            }))
        }
        _ => return None,
    })
}
