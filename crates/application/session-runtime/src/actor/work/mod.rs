//! The work inbox: idempotent enqueue (S3-3 §3.3, §3.5).
use crate::prelude::*;

use session::{
    ActorKey, CommandKindText, IdempotencyOutcome, IdempotencyRecord, IdempotencyRef,
    re_exports::{IdempotencyKey, ItemId, Timestamp},
};
use work_queue::{
    Actor, Attribution, CommandDigest, CommandKind, ItemPayload, Lane, TurnPayload, WorkCommand,
    WorkItem,
};

use crate::{EnqueueRequest, Enqueued, RuntimeEntity, ids};

use super::{SessionActor, now, turn::message_digests};

/// What an idempotency lookup found.
pub(super) enum Seen {
    /// A new key: the commit writes this reference.
    New(IdempotencyRef),
    /// The same command was applied; its item, if it has one.
    Replay(Option<ItemId>),
}

impl SessionActor {
    /// Enqueues at the lane tail, or replays an earlier enqueue with the same key.
    pub(super) async fn enqueue(&mut self, request: EnqueueRequest) -> Result<Enqueued, Error> {
        let EnqueueRequest { command, by, key } = request;
        if !matches!(command.lane(), Lane::Turn | Lane::Workspace) {
            return Err(session_runtime_err!(
                Unsupported { feature: "lane" },
                "only the turn and workspace lanes run in this version"
            ));
        }
        let digest = WorkCommand::Enqueue(command.clone()).digest();
        let reference = match self.check_key(by, key, digest).await? {
            Seen::Replay(item) => {
                let item = self.replayed(item).await?;
                return Ok(Enqueued {
                    item,
                    queue_change_seq: 0,
                    replayed: true,
                });
            }
            Seen::New(reference) => reference,
        };
        self.validate_payload(command.payload()).await?;
        let at = now()?;
        let id = ids::item_id()?;
        let mutation = self
            .session
            .queue()
            .enqueue(id, &command, Attribution { by, at })
            .map_err(Error::queue)?;
        let mut builder = self.session.begin(at);
        builder.queue(mutation);
        builder.idempotency(idempotency_record(
            reference,
            CommandKind::Enqueue,
            digest,
            Some(id),
            at,
        )?);
        let planned = builder
            .finish()
            .map_err(|source| Error::session(source, "enqueue planning failed"))?;
        let receipt = self.commit(planned).await?;
        let item =
            self.session.queue().item(id).cloned().ok_or_else(|| {
                session_runtime_err!(Internal, "an enqueued item is in the queue")
            })?;
        Ok(Enqueued {
            item,
            queue_change_seq: receipt.change_seqs.first().copied().unwrap_or_default(),
            replayed: false,
        })
    }

    /// Looks up a submitter's key: new, replay, or a conflict.
    pub(super) async fn check_key(
        &self,
        by: Actor,
        key: IdempotencyKey,
        digest: CommandDigest,
    ) -> Result<Seen, Error> {
        let reference = IdempotencyRef {
            actor_key: ActorKey::of(by, self.key.master_id),
            key,
        };
        let existing = self
            .read(self.db.idempotency(reference), "idempotency read failed")
            .await?;
        match existing {
            None => Ok(Seen::New(reference)),
            Some(record) if record.digest == digest => Ok(Seen::Replay(record.item_id)),
            Some(_) => Err(session_runtime_err!(
                IdempotencyConflict,
                "idempotency key was used for another command"
            )),
        }
    }

    /// Reads an item in any state.
    pub(super) async fn item_now(&self, item: ItemId) -> Result<WorkItem, Error> {
        if let Some(live) = self.session.queue().item(item) {
            return Ok(live.clone());
        }
        self.read(self.db.work_item(item), "work item read failed")
            .await?
            .ok_or_else(|| {
                session_runtime_err!(
                    NotFound {
                        entity: RuntimeEntity::Item
                    },
                    "no such work item"
                )
            })
    }

    async fn replayed(&self, item: Option<ItemId>) -> Result<WorkItem, Error> {
        let item =
            item.ok_or_else(|| session_runtime_err!(Internal, "an enqueue record names its item"))?;
        self.item_now(item).await
    }

    /// Checks what the payload names: registered blobs and existing turns.
    async fn validate_payload(&self, payload: &ItemPayload) -> Result<(), Error> {
        let tree = self.session.state().tree();
        let (message, turn) = match payload {
            ItemPayload::Turn(TurnPayload::Turn(message)) => (Some(message), None),
            ItemPayload::Turn(TurnPayload::EditAndResend { turn, message }) => {
                (Some(message), Some(*turn))
            }
            ItemPayload::Turn(TurnPayload::Regenerate { turn }) => (None, Some(*turn)),
            ItemPayload::Turn(TurnPayload::SetActiveBranch { leaf }) => (None, Some(*leaf)),
            _ => (None, None),
        };
        if turn.is_some_and(|turn| tree.turn(turn).is_none()) {
            return Err(session_runtime_err!(
                NotFound {
                    entity: RuntimeEntity::Turn
                },
                "no such turn"
            ));
        }
        if let Some(message) = message {
            let digests = message_digests(message);
            let found = self.lookup_blobs(&digests).await?;
            if digests.iter().any(|digest| !found.contains_key(digest)) {
                return Err(session_runtime_err!(
                    NotFound {
                        entity: RuntimeEntity::Blob
                    },
                    "message names an unregistered blob"
                ));
            }
        }
        Ok(())
    }
}

/// The idempotency row of a command.
pub(super) fn idempotency_record(
    reference: IdempotencyRef,
    kind: CommandKind,
    digest: CommandDigest,
    item_id: Option<ItemId>,
    at: Timestamp,
) -> Result<IdempotencyRecord, Error> {
    let outcome = IdempotencyOutcome::new(Vec::new())
        .map_err(|source| Error::session(source, "idempotency outcome rejected"))?;
    Ok(IdempotencyRecord {
        reference,
        command_kind: CommandKindText::Queue(kind),
        digest,
        item_id,
        outcome,
        created_at: at,
    })
}
