//! Fixtures for queue, upload and lifecycle tests.

use hn_code_client_state::Effect;
use hn_code_client_state::view::{Intent, Mutation};
use id_base::ItemId;
use protocol::{
    ClientBody, Corr, ErrorDetail, ItemKind, ItemState, ItemStateW, LaneKind, LaneW, Page,
    QueueChange, QueueChangeEntry, QueueChanges, QueueCursor, QueueSnapshotPage, ServerBody,
    SubHead, SubId, Subscribed, UnixMillis, WireActor, WireCodec, WireError, WorkItemSummary,
};

use crate::common::{Harness, qsession, sends, welcome};

pub(crate) fn item_id(byte: u8) -> ItemId {
    ItemId::from_bytes([byte; 16])
}

/// A turn-lane item at `position` with `revision`.
pub(crate) fn item(byte: u8, position: u32, state: ItemState, revision: u32) -> WorkItemSummary {
    WorkItemSummary {
        item_id: item_id(byte),
        lane: LaneW {
            kind: LaneKind::TURN,
            key: None,
        },
        kind: ItemKind::TURN,
        position,
        state: ItemStateW {
            state,
            outcome: None,
        },
        revision,
        delivery: Some(protocol::Delivery::NextTurn),
        overrides: Some(protocol::TurnOverrides::default()),
        preview: format!("item {byte}"),
        turn_id: None,
        retry_of: None,
        target: None,
        submitted_by: WireActor::Master,
        submitted_at_ms: UnixMillis(i64::from(byte)),
        last_edited_by: None,
        updated_at_ms: UnixMillis(i64::from(byte)),
        ext: Vec::new(),
    }
}

/// The same item in the workspace lane.
pub(crate) fn workspace_item(byte: u8, position: u32) -> WorkItemSummary {
    WorkItemSummary {
        lane: LaneW {
            kind: LaneKind::WORKSPACE,
            key: None,
        },
        kind: ItemKind::EXECUTE,
        delivery: None,
        overrides: None,
        ..item(byte, position, ItemState::QUEUED, 1)
    }
}

pub(crate) fn snapshot(items: Vec<WorkItemSummary>, cursor: u64) -> ServerBody {
    ServerBody::QueueSnapshotPage(QueueSnapshotPage {
        page: Page::Last,
        items,
        cursor: QueueCursor { change_seq: cursor },
    })
}

pub(crate) fn changes(entries: Vec<(u64, QueueChange)>) -> ServerBody {
    ServerBody::QueueChanges(QueueChanges {
        changes: entries
            .into_iter()
            .map(|(change_seq, change)| QueueChangeEntry { change_seq, change })
            .collect(),
    })
}

pub(crate) fn rpc_error(detail: &ErrorDetail) -> ServerBody {
    ServerBody::WireError(WireError::new(detail, "refused", None).unwrap())
}

pub(crate) fn precondition(current: &protocol::PreconditionCurrent) -> ServerBody {
    rpc_error(&ErrorDetail::PreconditionFailed {
        current: current.to_open().unwrap(),
    })
}

pub(crate) fn edited(item: WorkItemSummary, seq: u64) -> ServerBody {
    ServerBody::QueueItemEdited(protocol::QueueItemEdited {
        item,
        queue_change_seq: seq,
        replayed: protocol::Replayed::No,
    })
}

pub(crate) fn enqueued(item: WorkItemSummary, seq: u64) -> ServerBody {
    ServerBody::Enqueued(protocol::Enqueued {
        item,
        queue_change_seq: seq,
        replayed: protocol::Replayed::No,
    })
}

/// The `(corr, body)` of every request among `effects`.
pub(crate) fn requests(effects: &[Effect]) -> Vec<(Corr, &ClientBody)> {
    sends(effects)
        .into_iter()
        .map(|frame| (frame.parts.corr, &frame.body))
        .collect()
}

/// The one request matching `wanted`.
pub(crate) fn request(
    effects: &[Effect],
    wanted: impl Fn(&ClientBody) -> bool,
) -> (Corr, &ClientBody) {
    let found: Vec<_> = requests(effects)
        .into_iter()
        .filter(|(_, body)| wanted(body))
        .collect();
    assert_eq!(found.len(), 1, "one matching request, got {found:?}");
    found[0]
}

impl Harness {
    /// Connects with `codec` negotiated and answers the session-list subscribe.
    pub(crate) fn ready_with_codec(codec: WireCodec) -> Self {
        let mut harness = Self::new();
        harness.add_master(None);
        harness.transport(hn_code_client_state::TransportEvent::Connected);
        harness.handshake(crate::common::MASTER_KEY);
        let mut body = welcome(Some(crate::common::paired_device()));
        if let ServerBody::Welcome(welcome) = &mut body {
            welcome.codec = protocol::CodecName::from(codec);
            welcome.limits = protocol::LimitsW::paired(codec, 45_000);
        }
        let effects = harness.notice(body);
        for frame in sends(&effects) {
            if matches!(frame.body, ClientBody::SubscribeSessionList(_)) {
                harness.reply(
                    frame.parts.corr,
                    ServerBody::Subscribed(Subscribed {
                        head: SubHead::Feed { head_seq: 0 },
                    }),
                );
            }
        }
        harness
    }

    /// Follows `SESSION`'s queue and answers the subscribe; returns the sub.
    pub(crate) fn open_queue(&mut self) -> SubId {
        let (_, effects) = self.intent(Intent::OpenQueue {
            session: qsession(),
            include_terminal: 8,
        });
        self.answer_queue_subscribe(&effects)
    }

    pub(crate) fn answer_queue_subscribe(&mut self, effects: &[Effect]) -> SubId {
        let frame = sends(effects)
            .into_iter()
            .find(|frame| matches!(frame.body, ClientBody::SubscribeQueue(_)))
            .expect("a queue subscribe was sent");
        let (corr, sub) = (frame.parts.corr, frame.parts.sub);
        self.reply(
            corr,
            ServerBody::Subscribed(Subscribed {
                head: SubHead::Queue { head_change_seq: 0 },
            }),
        );
        sub
    }

    pub(crate) fn queue(&self) -> hn_code_client_state::view::QueueView {
        self.state.queue(qsession()).expect("queue is followed")
    }

    pub(crate) fn mutate(
        &mut self,
        mutation: Mutation,
    ) -> (hn_code_client_state::view::IntentId, Vec<Effect>) {
        self.intent(Intent::Mutate(mutation))
    }
}
