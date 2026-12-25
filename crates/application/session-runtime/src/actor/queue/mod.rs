//! Queue edits, retry, queue reads and the queue feed registration (S3-1 §2.4, §2.6).
use crate::prelude::*;

use std::sync::Arc;

use session::QueueSnapshot;
use work_queue::{Attribution, CommandKind, EditCommand, Lane, WorkCommand};

use crate::{
    EditRequest, Edited, Enqueued, MAX_INCLUDE_TERMINAL, QueueSubscribeRequest, QueueSubscription,
    RetryRequest, ids, queue_feed::QueueAttach,
};

use super::{
    SessionActor, now,
    work::{Seen, idempotency_record},
};

/// The only background lane key this version runs.
pub(crate) const TITLE_LANE: &str = "title";

impl SessionActor {
    /// Fails `Archived` once the work gate is closed.
    pub(super) fn ensure_open(&self) -> Result<(), Error> {
        if self.archived {
            return Err(session_runtime_err!(Archived, "the session is archived"));
        }
        Ok(())
    }

    /// Refuses lanes this version does not run.
    pub(super) fn ensure_lane_runs(lane: &Lane) -> Result<(), Error> {
        match lane {
            Lane::Turn | Lane::Workspace => Ok(()),
            Lane::Background(key) if key.as_str() == TITLE_LANE => Ok(()),
            _ => Err(session_runtime_err!(
                Unsupported { feature: "lane" },
                "this lane does not run in this version"
            )),
        }
    }

    /// Plans and commits one queue edit, or replays it.
    pub(super) async fn edit(&mut self, request: EditRequest) -> Result<Edited, Error> {
        self.ensure_open()?;
        let EditRequest {
            command,
            by,
            key,
            uploads,
        } = request;
        let item_id = command.item();
        let digest = WorkCommand::Edit(command.clone()).digest();
        let reference = match self.check_key(by, key, digest).await? {
            Seen::Replay(_) => {
                return Ok(Edited {
                    item: self.item_now(item_id).await?,
                    queue_change_seq: 0,
                    replayed: true,
                });
            }
            Seen::New(reference) => reference,
        };
        let adopted = match &command {
            EditCommand::Replace { payload, .. } => {
                self.validate_payload(payload, &uploads).await?
            }
            _ => Vec::new(),
        };
        let at = now()?;
        let mutations = match self.session.queue().edit(&command, Attribution { by, at }) {
            Ok(mutations) => mutations,
            Err(error) if matches!(error.kind(), work_queue::ErrorKind::ItemNotFound { .. }) => {
                // Terminal rows live only in the store: report their state.
                self.item_now(item_id)
                    .await?
                    .ensure_queued()
                    .map_err(Error::queue)?;
                return Err(Error::queue(error));
            }
            Err(error) => return Err(Error::queue(error)),
        };
        let mut builder = self.session.begin(at);
        for blob in &adopted {
            builder.register_blob(blob);
        }
        builder.queue_all(mutations);
        builder
            .withdraw_gone_choice(by, &mut self.ids)
            .map_err(|source| Error::session(source, "question not withdrawn"))?;
        builder.idempotency(idempotency_record(
            reference,
            edit_kind(&command),
            digest,
            Some(item_id),
            at,
        )?);
        let planned = builder
            .finish()
            .map_err(|source| Error::session(source, "queue edit planning failed"))?;
        let receipt = self.commit(planned).await?;
        // The head, its overrides or its payload may have changed: admit afresh.
        self.admission = None;
        self.asked_for = None;
        Ok(Edited {
            item: self.item_now(item_id).await?,
            queue_change_seq: receipt.change_seqs.last().copied().unwrap_or_default(),
            replayed: false,
        })
    }

    /// Plans and commits a retry, or replays it.
    pub(super) async fn retry(&mut self, request: RetryRequest) -> Result<Enqueued, Error> {
        self.ensure_open()?;
        let RetryRequest { command, by, key } = request;
        let digest = WorkCommand::Retry(command).digest();
        let reference = match self.check_key(by, key, digest).await? {
            Seen::Replay(item) => {
                let item = item.ok_or_else(|| {
                    session_runtime_err!(Internal, "a retry record names its item")
                })?;
                return Ok(Enqueued {
                    item: self.item_now(item).await?,
                    queue_change_seq: 0,
                    replayed: true,
                });
            }
            Seen::New(reference) => reference,
        };
        let original = self.item_now(command.item).await?;
        Self::ensure_lane_runs(original.lane())?;
        let at = now()?;
        let id = ids::item_id()?;
        let mutation = self
            .session
            .queue()
            .retry(id, &command, &original, Attribution { by, at })
            .map_err(Error::queue)?;
        let mut builder = self.session.begin(at);
        builder.queue(mutation);
        builder.idempotency(idempotency_record(
            reference,
            CommandKind::Retry,
            digest,
            Some(id),
            at,
        )?);
        let planned = builder
            .finish()
            .map_err(|source| Error::session(source, "retry planning failed"))?;
        let receipt = self.commit(planned).await?;
        Ok(Enqueued {
            item: self.item_now(id).await?,
            queue_change_seq: receipt.change_seqs.first().copied().unwrap_or_default(),
            replayed: false,
        })
    }

    /// One read of the live items and the newest finished ones.
    pub(super) async fn list_queue(&self, include_terminal: u16) -> Result<QueueSnapshot, Error> {
        check_include_terminal(include_terminal)?;
        self.read(
            self.db.queue_snapshot(u32::from(include_terminal)),
            "queue snapshot read failed",
        )
        .await
    }

    /// Checks the cursor against the published position and attaches the feed.
    pub(super) fn register_queue(
        &self,
        request: QueueSubscribeRequest,
    ) -> Result<QueueSubscription, Error> {
        check_include_terminal(request.include_terminal)?;
        let head = self.publisher.queue_head();
        if request
            .from
            .is_some_and(|from| from > head.borrow().change_seq)
        {
            return Err(session_runtime_err!(
                CursorMismatch,
                "queue cursor is past this session's queue position"
            ));
        }
        Ok(QueueSubscription::new(QueueAttach {
            db: Arc::clone(&self.db),
            store_deadline: self.config.parts().store_op_deadline,
            head,
            request,
        }))
    }
}

fn check_include_terminal(include_terminal: u16) -> Result<(), Error> {
    if include_terminal > MAX_INCLUDE_TERMINAL {
        return Err(session_runtime_err!(
            InvalidRequest {
                field: "include_terminal"
            },
            "too many finished items requested"
        ));
    }
    Ok(())
}

const fn edit_kind(command: &EditCommand) -> CommandKind {
    match command {
        EditCommand::Move { .. } => CommandKind::MoveItem,
        EditCommand::Replace { .. } => CommandKind::ReplaceItem,
        EditCommand::SetOptions { .. } => CommandKind::SetItemOptions,
        EditCommand::Cancel { .. } => CommandKind::CancelItem,
    }
}
