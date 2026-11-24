//! Queue requests: edits, retry, `ListQueue`, `GetWorkItem`, and upload adoption for
//! messages (S3-2 §3.5, S3-3 §7.3).
use crate::prelude::*;

use id_base::{SessionId, UploadId};
use integrity_base::BlobDigest;
use protocol::{
    Kind, MAX_ATTEMPTS, MAX_LINKED, Page, QueueItemEdited, QueuePage, ServerBody, WireError,
    WorkItemDetail,
};
use session::re_exports::BlobRef;
use session_runtime::{EditRequest, EnqueueRequest};

use super::{failed, fits};
use crate::{
    conn::Conn,
    wire::{errors::internal, inbound::queue, outbound},
};

/// Finished uploads of this device a message names, to adopt in the same commit.
pub(crate) struct Adoption {
    session: SessionId,
    uploads: Vec<UploadId>,
    blobs: Vec<BlobRef>,
}

impl Adoption {
    /// Looks up what `content` and `attachments` name among this device's finished uploads.
    pub(super) async fn of(
        conn: &Conn,
        session: SessionId,
        content: &protocol::MessageContent,
        attachments: &[protocol::AttachmentRefW],
    ) -> Result<Self, WireError> {
        let mut digests: Vec<BlobDigest> = attachments
            .iter()
            .map(|attachment| BlobDigest::from_bytes(attachment.blob.digest.into_bytes()))
            .collect();
        if let protocol::MessageContent::Blob { blob, .. } = content {
            digests.push(BlobDigest::from_bytes(blob.digest.into_bytes()));
        }
        let Some(owner) = conn.device() else {
            return Ok(Self::none(session));
        };
        let found = conn
            .shared
            .uploads
            .adoptable(session, owner, &digests)
            .await
            .map_err(|_error| internal("staged uploads not read"))?;
        Ok(Self {
            session,
            uploads: found.iter().map(|found| found.upload).collect(),
            blobs: found.into_iter().map(|found| found.blob).collect(),
        })
    }

    const fn none(session: SessionId) -> Self {
        Self {
            session,
            uploads: Vec::new(),
            blobs: Vec::new(),
        }
    }

    pub(super) fn blobs(&self) -> Vec<BlobRef> {
        self.blobs.clone()
    }

    /// After the commit: the adopted blobs are registered, so their staging goes.
    pub(super) async fn done(self, conn: &Conn) {
        if self.uploads.is_empty() {
            return;
        }
        let Some(owner) = conn.device() else {
            return;
        };
        conn.shared
            .uploads
            .adopted(self.session, owner, &self.uploads)
            .await;
    }
}

/// Enqueues a message-carrying request, adopting the uploads it names.
pub(super) async fn enqueue_message(
    conn: &Conn,
    kind: Kind,
    session_id: SessionId,
    mut request: EnqueueRequest,
    adoption: Adoption,
) -> Result<ServerBody, WireError> {
    request.uploads = adoption.blobs();
    let answer = super::work::enqueue(conn, kind, session_id, request).await?;
    adoption.done(conn).await;
    Ok(answer)
}

async fn edit(
    conn: &Conn,
    kind: Kind,
    session_id: SessionId,
    request: EditRequest,
) -> Result<ServerBody, WireError> {
    let edited = conn
        .shared
        .runtime
        .edit_item(session_id, request)
        .await
        .map_err(failed(conn, kind))?;
    Ok(ServerBody::QueueItemEdited(QueueItemEdited {
        item: outbound::work_item(&edited.item),
        queue_change_seq: edited.queue_change_seq,
        replayed: outbound::replayed(edited.replayed),
    }))
}

pub(super) async fn move_item(
    conn: &Conn,
    body: &protocol::MoveQueueItem,
) -> Result<ServerBody, WireError> {
    let request = queue::move_item(body, conn.queue_actor())?;
    edit(conn, Kind::MOVE_QUEUE_ITEM, body.session_id, request).await
}

pub(super) async fn set_options(
    conn: &Conn,
    body: &protocol::SetQueueItemOptions,
) -> Result<ServerBody, WireError> {
    let request = queue::set_options(body, conn.queue_actor())?;
    edit(conn, Kind::SET_QUEUE_ITEM_OPTIONS, body.session_id, request).await
}

pub(super) async fn cancel(
    conn: &Conn,
    body: &protocol::CancelQueueItem,
) -> Result<ServerBody, WireError> {
    let request = queue::cancel(body, conn.queue_actor())?;
    edit(conn, Kind::CANCEL_QUEUE_ITEM, body.session_id, request).await
}

/// Replaces within the current item's family; the item's revision guards the read.
pub(super) async fn replace(
    conn: &Conn,
    body: &protocol::ReplaceQueueItem,
) -> Result<ServerBody, WireError> {
    let kind = Kind::REPLACE_QUEUE_ITEM;
    let current = conn
        .shared
        .runtime
        .work_item(body.session_id, body.item_id)
        .await
        .map_err(failed(conn, kind))?;
    let adoption = Adoption::of(conn, body.session_id, &body.content, &body.attachments).await?;
    let request = queue::replace_item(body, &current, conn.queue_actor(), adoption.blobs())?;
    let answer = edit(conn, kind, body.session_id, request).await?;
    adoption.done(conn).await;
    Ok(answer)
}

pub(super) async fn retry(
    conn: &Conn,
    body: &protocol::EnqueueRetry,
) -> Result<ServerBody, WireError> {
    let request = queue::retry(body, conn.queue_actor())?;
    let enqueued = conn
        .shared
        .runtime
        .retry(body.session_id, request)
        .await
        .map_err(failed(conn, Kind::ENQUEUE_RETRY))?;
    Ok(ServerBody::Enqueued(protocol::Enqueued {
        item: outbound::work_item(&enqueued.item),
        queue_change_seq: enqueued.queue_change_seq,
        replayed: outbound::replayed(enqueued.replayed),
    }))
}

/// Every live item and the newest finished ones; `More` when the frame cut the list.
pub(super) async fn list(conn: &Conn, body: &protocol::ListQueue) -> Result<ServerBody, WireError> {
    let snapshot = conn
        .shared
        .runtime
        .list_queue(body.session_id, body.include_terminal)
        .await
        .map_err(failed(conn, Kind::LIST_QUEUE))?;
    let mut page = QueuePage {
        items: snapshot.items.iter().map(outbound::work_item).collect(),
        queue_change_seq: snapshot.meta.next_change_seq.saturating_sub(1),
        page: Page::Last,
    };
    while !fits(conn, ServerBody::QueuePage(page.clone())) && !page.items.is_empty() {
        page.items.truncate(page.items.len() / 2);
        page.page = Page::More;
    }
    Ok(ServerBody::QueuePage(page))
}

pub(super) async fn work_item(
    conn: &Conn,
    body: &protocol::GetWorkItem,
) -> Result<ServerBody, WireError> {
    let item = conn
        .shared
        .runtime
        .work_item(body.session_id, body.item_id)
        .await
        .map_err(failed(conn, Kind::GET_WORK_ITEM))?;
    let payload = outbound::work_item_payload(&item)
        .and_then(|payload| payload.to_open().ok())
        .ok_or_else(|| internal("work item payload not encoded"))?;
    let history = conn
        .shared
        .runtime
        .item_history(body.session_id, body.item_id, MAX_ATTEMPTS.min(MAX_LINKED))
        .await
        .map_err(failed(conn, Kind::GET_WORK_ITEM))?;
    Ok(ServerBody::WorkItemDetail(WorkItemDetail {
        item: outbound::work_item(&item),
        payload,
        attempts: history.attempts.iter().map(outbound::attempt).collect(),
        linked: history.linked,
    }))
}
