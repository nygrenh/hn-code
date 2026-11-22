//! Queue edits, retry and the queue feed request (S3-2 §3.5, §3.7).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use id_base::SessionId;
use protocol::WireError;
use session::re_exports::BlobRef;
use session_runtime::{EditRequest, QueueSubscribeRequest, RetryRequest};
use work_queue::{
    Delivery, EditCommand, ItemPayload, ItemRevision, MoveTo, RetryCommand, TurnPayload, WorkItem,
};

use super::{overrides, turn_message};
use crate::wire::errors::malformed_request;

fn revision(value: u32) -> Result<ItemRevision, WireError> {
    ItemRevision::new(value).map_err(|_zero| malformed_request("expected_revision"))
}

const fn delivery(delivery: protocol::Delivery) -> Delivery {
    match delivery {
        protocol::Delivery::NextTurn => Delivery::NextTurn,
        protocol::Delivery::Steer => Delivery::Steer,
    }
}

pub(crate) fn move_item(
    body: &protocol::MoveQueueItem,
    by: work_queue::Actor,
) -> Result<EditRequest, WireError> {
    let to = match body.to {
        protocol::MoveTo::Head => MoveTo::Head,
        protocol::MoveTo::Tail => MoveTo::Tail,
        protocol::MoveTo::Before(anchor) => MoveTo::Before(anchor),
        protocol::MoveTo::After(anchor) => MoveTo::After(anchor),
    };
    Ok(EditRequest {
        command: EditCommand::Move {
            item: body.item_id,
            expected: revision(body.expected_revision)?,
            to,
        },
        by,
        key: body.idempotency_key,
        uploads: Vec::new(),
    })
}

/// A replacement in the family of `current`: an edit-and-resend keeps its turn.
pub(crate) fn replace_item(
    body: &protocol::ReplaceQueueItem,
    current: &WorkItem,
    by: work_queue::Actor,
    uploads: Vec<BlobRef>,
) -> Result<EditRequest, WireError> {
    let message = turn_message(&body.content, &body.attachments)?;
    let payload = match current.payload() {
        ItemPayload::Turn(TurnPayload::EditAndResend { turn, .. }) => TurnPayload::EditAndResend {
            turn: *turn,
            message,
        },
        // Any other kind is refused by the queue as a kind mismatch.
        _ => TurnPayload::Turn(message),
    };
    Ok(EditRequest {
        command: EditCommand::Replace {
            item: body.item_id,
            expected: revision(body.expected_revision)?,
            payload: ItemPayload::Turn(payload),
        },
        by,
        key: body.idempotency_key,
        uploads,
    })
}

pub(crate) fn set_options(
    body: &protocol::SetQueueItemOptions,
    by: work_queue::Actor,
) -> Result<EditRequest, WireError> {
    Ok(EditRequest {
        command: EditCommand::SetOptions {
            item: body.item_id,
            expected: revision(body.expected_revision)?,
            delivery: body.delivery.map(delivery),
            overrides: body.overrides.map(overrides).transpose()?,
        },
        by,
        key: body.idempotency_key,
        uploads: Vec::new(),
    })
}

pub(crate) fn cancel(
    body: &protocol::CancelQueueItem,
    by: work_queue::Actor,
) -> Result<EditRequest, WireError> {
    Ok(EditRequest {
        command: EditCommand::Cancel {
            item: body.item_id,
            expected: body.expected_revision.map(revision).transpose()?,
        },
        by,
        key: body.idempotency_key,
        uploads: Vec::new(),
    })
}

pub(crate) fn retry(
    body: &protocol::EnqueueRetry,
    by: work_queue::Actor,
) -> Result<RetryRequest, WireError> {
    Ok(RetryRequest {
        command: RetryCommand {
            item: body.item_id,
            overrides: body.overrides.map(overrides).transpose()?,
        },
        by,
        key: body.idempotency_key,
    })
}

pub(crate) const fn subscribe_queue(
    body: &protocol::SubscribeQueue,
) -> (SessionId, QueueSubscribeRequest) {
    let request = QueueSubscribeRequest {
        from: match body.from {
            Some(cursor) => Some(cursor.change_seq),
            None => None,
        },
        include_terminal: body.include_terminal,
    };
    (body.session_id, request)
}
