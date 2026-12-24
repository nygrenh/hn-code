//! The work inbox: idempotent enqueue (S3-3 §3.3, §3.5).
use crate::prelude::*;

use session::{
    ActorKey, CommandKindText, IdempotencyOutcome, IdempotencyRecord, IdempotencyRef,
    re_exports::{BlobRef, IdempotencyKey, ItemId, Timestamp},
};
use work_queue::{
    Actor, Attribution, BackgroundPayload, CommandDigest, CommandKind, ItemPayload, MessageContent,
    TurnPayload, WorkCommand, WorkItem,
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
        self.ensure_open()?;
        let EnqueueRequest {
            command,
            by,
            key,
            uploads,
        } = request;
        Self::ensure_lane_runs(command.lane())?;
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
        let adopted = self.validate_payload(command.payload(), &uploads).await?;
        let at = now()?;
        let id = ids::item_id()?;
        let mutation = self
            .session
            .queue()
            .enqueue(id, &command, Attribution { by, at })
            .map_err(Error::queue)?;
        let mut builder = self.session.begin(at);
        for blob in &adopted {
            builder.register_blob(blob);
        }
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

    /// Checks what the payload names: blobs and existing turns. A blob without a row
    /// must be one of `uploads` with the size the message names; those are returned for
    /// the commit to register (adoption, S3-3 §7.3).
    pub(super) async fn validate_payload(
        &self,
        payload: &ItemPayload,
        uploads: &[BlobRef],
    ) -> Result<Vec<BlobRef>, Error> {
        let tree = self.session.state().tree();
        let (message, turn) = match payload {
            ItemPayload::Turn(TurnPayload::Turn(message)) => (Some(message), None),
            ItemPayload::Turn(TurnPayload::EditAndResend { turn, message }) => {
                (Some(message), Some(*turn))
            }
            ItemPayload::Turn(TurnPayload::Regenerate { turn }) => (None, Some(*turn)),
            ItemPayload::Turn(TurnPayload::SetActiveBranch { leaf }) => (None, Some(*leaf)),
            ItemPayload::Turn(TurnPayload::SelectContextRoot(select)) => {
                if select.root.is_some_and(|root| tree.root(root).is_none()) {
                    return Err(session_runtime_err!(
                        NotFound {
                            entity: RuntimeEntity::ContextRoot
                        },
                        "no such summary"
                    ));
                }
                (None, Some(select.turn))
            }
            ItemPayload::Background(BackgroundPayload::GenerateTitle { from_turn }) => {
                (None, Some(*from_turn))
            }
            ItemPayload::Turn(TurnPayload::CarryOutPlan(_)) => {
                return Err(session_runtime_err!(
                    InvalidRequest { field: "payload" },
                    "work on a plan starts when the plan is accepted"
                ));
            }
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
        let Some(message) = message else {
            return Ok(Vec::new());
        };
        let replaces_work = turn
            .and_then(|turn| tree.turn(turn))
            .is_some_and(|turn| turn.plan_id.is_some());
        if message.is_empty() && !replaces_work {
            return Err(session_runtime_err!(
                InvalidRequest { field: "message" },
                "the message is empty"
            ));
        }
        let content_size = match message.content() {
            MessageContent::Blob { digest, len, .. } => Some((*digest, *len)),
            MessageContent::Inline(_) => None,
        };
        let digests = message_digests(message);
        let found = self.lookup_blobs(&digests).await?;
        let mut adopted: Vec<BlobRef> = Vec::new();
        for digest in digests {
            if found.contains_key(&digest) || adopted.iter().any(|blob| blob.digest == digest) {
                continue;
            }
            let upload = uploads.iter().find(|upload| {
                upload.digest == digest
                    && content_size
                        .is_none_or(|(content, len)| content != digest || len == upload.size)
            });
            let Some(upload) = upload else {
                return Err(session_runtime_err!(
                    NotFound {
                        entity: RuntimeEntity::Blob
                    },
                    "message names an unregistered blob"
                ));
            };
            adopted.push(upload.clone());
        }
        Ok(adopted)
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
