//! Open blocks seen by one session sub, so the endpoint can resend a tail after it dropped
//! deltas under pressure (S3-2 §5.3-§5.4).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::collections::BTreeMap;

use event_records::{EventBody, EventKind};
use id_base::{BlockId, TurnId};
use protocol::{BlockKind, BlockSnapshot, MAX_BODY, MAX_SNAPSHOT_TEXT, WireCodec, json_fit_suffix};
use session_runtime::re_exports::EncodedRecord;

/// Room left for the snapshot's other fields and the frame header.
const SNAPSHOT_OVERHEAD: usize = 512;

struct Open {
    turn: TurnId,
    kind: BlockKind,
    tail: String,
    omitted: u64,
    last_seq: u32,
    /// The endpoint dropped deltas; a snapshot is owed.
    gapped: bool,
    /// The runtime dropped deltas; its own snapshot follows.
    runtime_gap: bool,
}

/// The open blocks of one sub.
#[derive(Default)]
pub(crate) struct Blocks {
    open: BTreeMap<BlockId, Open>,
}

impl Blocks {
    /// Follows block starts and ends in durable records.
    pub(crate) fn observe(&mut self, record: &EncodedRecord) {
        let kind = record.record().kind();
        if kind != EventKind::BLOCK_STARTED
            && kind != EventKind::BLOCK_COMPLETED
            && kind != EventKind::BLOCK_ABORTED
        {
            return;
        }
        match record.record().decode_body() {
            Ok(EventBody::BlockStarted(started)) => {
                self.open.insert(
                    started.block_id,
                    Open {
                        turn: started.turn_id,
                        kind: BlockKind::new(started.kind.code()),
                        tail: String::new(),
                        omitted: 0,
                        last_seq: 0,
                        gapped: false,
                        runtime_gap: false,
                    },
                );
            }
            Ok(EventBody::BlockCompleted(completed)) => {
                self.open.remove(&completed.block_id);
            }
            Ok(EventBody::BlockAborted(aborted)) => {
                self.open.remove(&aborted.block_id);
            }
            _ => {}
        }
    }

    /// Takes the runtime's snapshot as the block's state.
    pub(crate) fn snapshot(&mut self, snapshot: &session_runtime::BlockSnapshot) {
        self.open.insert(
            snapshot.block_id,
            Open {
                turn: snapshot.turn_id,
                kind: BlockKind::new(snapshot.kind.code()),
                tail: snapshot.text.clone(),
                omitted: snapshot.omitted_prefix_bytes,
                last_seq: snapshot.upto_delta_seq,
                gapped: false,
                runtime_gap: false,
            },
        );
    }

    /// Appends a delta; `true` when it may be forwarded.
    pub(crate) fn delta(&mut self, block: BlockId, seq: u32, text: &str) -> bool {
        let Some(open) = self.open.get_mut(&block) else {
            return true;
        };
        open.tail.push_str(text);
        open.last_seq = seq;
        if open.tail.len() > MAX_SNAPSHOT_TEXT {
            let mut cut = open.tail.len().saturating_sub(MAX_SNAPSHOT_TEXT);
            while !open.tail.is_char_boundary(cut) {
                cut = cut.saturating_add(1);
            }
            open.omitted = open.omitted.saturating_add(cut as u64);
            open.tail = open.tail.split_off(cut);
        }
        !open.gapped && !open.runtime_gap
    }

    /// The endpoint dropped a delta of `block`; `true` the first time, when a gap is owed.
    pub(crate) fn drop_delta(&mut self, block: BlockId) -> bool {
        match self.open.get_mut(&block) {
            Some(open) if !open.gapped => {
                open.gapped = true;
                true
            }
            Some(_) => false,
            None => true,
        }
    }

    pub(crate) fn runtime_gap(&mut self, block: BlockId) {
        if let Some(open) = self.open.get_mut(&block) {
            open.runtime_gap = true;
        }
    }

    pub(crate) fn has_gaps(&self) -> bool {
        self.open
            .values()
            .any(|open| open.gapped && !open.runtime_gap)
    }

    /// Snapshots of every gapped block; the gaps are cleared.
    pub(crate) fn take_snapshots(&mut self, codec: WireCodec) -> Vec<BlockSnapshot> {
        let mut snapshots = Vec::new();
        for (block, open) in &mut self.open {
            if !open.gapped || open.runtime_gap {
                continue;
            }
            open.gapped = false;
            snapshots.push(fit(
                codec,
                BlockSnapshot {
                    turn_id: open.turn,
                    block_id: *block,
                    block_kind: open.kind,
                    upto_delta_seq: open.last_seq,
                    omitted_prefix_bytes: open.omitted,
                    text: open.tail.clone(),
                },
            ));
        }
        snapshots
    }
}

/// Converts and trims a runtime snapshot to the encoded frame budget.
pub(crate) fn wire_snapshot(
    codec: WireCodec,
    snapshot: &session_runtime::BlockSnapshot,
) -> BlockSnapshot {
    fit(
        codec,
        BlockSnapshot {
            turn_id: snapshot.turn_id,
            block_id: snapshot.block_id,
            block_kind: BlockKind::new(snapshot.kind.code()),
            upto_delta_seq: snapshot.upto_delta_seq,
            omitted_prefix_bytes: snapshot.omitted_prefix_bytes,
            text: snapshot.text.clone(),
        },
    )
}

/// Keeps the tail that fits both the decoded cap and, in JSON, the escaped frame (S4 R-14).
fn fit(codec: WireCodec, mut snapshot: BlockSnapshot) -> BlockSnapshot {
    let text = std::mem::take(&mut snapshot.text);
    let mut start = text.len().saturating_sub(MAX_SNAPSHOT_TEXT);
    while !text.is_char_boundary(start) {
        start = start.saturating_add(1);
    }
    let tail = text.get(start..).unwrap_or_default();
    if codec == WireCodec::Json {
        let fitted = json_fit_suffix(tail, MAX_BODY.saturating_sub(SNAPSHOT_OVERHEAD)).len();
        start = text.len().saturating_sub(fitted);
    }
    snapshot.omitted_prefix_bytes = snapshot.omitted_prefix_bytes.saturating_add(start as u64);
    snapshot.text = text.get(start..).unwrap_or_default().to_owned();
    snapshot
}
