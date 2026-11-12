//! Child requests: one transaction per turn fact, acked after commit.
use crate::prelude::*;

use std::time::Duration;

use session::{
    ApprovalDecision, ApprovalRequested, BlockCompleted, BlockStarted, ContentPlacement,
    ModelCallCompleted, ModelCallStarted, PlannedCommit, SessionEvent, ToolCallCompleted,
    ToolCallRequested, ToolCallStarted, ToolDecision, place_args,
    re_exports::{ArgsContent, BlockId, BlockKind, BoundedText, ItemId, TurnId},
};
use tokio::sync::oneshot;
use turn_engine::{ApprovalVerdict, TurnFact};
use work_queue::{Actor, Attribution, QueueChangeKind};

use crate::port::{ChildMessage, ChildRequest};

use super::{SessionActor, now, turn::message_digests};

/// The fixed denial of P3: approvals arrive in P4.
const NO_APPROVALS: &str = "approvals are not available yet";

impl SessionActor {
    /// Serves one request of the running turn; requests of a finished turn are dropped.
    pub(super) async fn on_child(&mut self, (turn, request): ChildMessage) -> Result<(), Error> {
        if self.turn.as_ref().is_none_or(|child| child.turn != turn) {
            return Ok(());
        }
        match request {
            ChildRequest::Commit(fact, reply) => {
                let result = self.commit_fact(turn, fact).await;
                engine_respond(reply, result)
            }
            ChildRequest::DeliverSteer(before_round, reply) => {
                let result = self.deliver_steer(before_round).await;
                engine_respond(reply, result)
            }
            ChildRequest::PendingSteer(reply) => {
                let pending = self
                    .session
                    .queue()
                    .pending_steer()
                    .into_iter()
                    .map(work_queue::WorkItem::id)
                    .collect();
                engine_respond(reply, Ok(pending))
            }
            ChildRequest::ReadPolicy(reply) => {
                let policy = self.session.state().policy().clone();
                engine_respond(reply, Ok(policy))
            }
            ChildRequest::AwaitApproval(_wait, reply) => {
                let result = self.deny_pending_approval().await;
                engine_respond(reply, result)
            }
        }
    }

    async fn commit_fact(&mut self, turn: TurnId, fact: TurnFact) -> Result<(), Error> {
        let (events, opened, closed) = self.fact_events(turn, fact).await?;
        let mut builder = self.session.begin(now()?);
        for event in events {
            let id = session::IdSource::event_id(&mut self.ids)
                .map_err(|source| Error::session(source, "id minting failed"))?;
            builder
                .event(id, Actor::Master, event)
                .map_err(|source| Error::session(source, "event rejected"))?;
        }
        let planned = builder
            .finish()
            .map_err(|source| Error::session(source, "commit rejected"))?;
        self.commit(planned).await?;
        if let Some((block, kind)) = opened {
            self.live.open(block, turn, kind);
        }
        if let Some(block) = closed {
            self.live.close(block);
        }
        Ok(())
    }

    /// The events of one fact, with the block it opens or closes.
    async fn fact_events(&mut self, turn: TurnId, fact: TurnFact) -> Result<FactEvents, Error> {
        let record = self
            .session
            .state()
            .tree()
            .turn(turn)
            .cloned()
            .ok_or_else(|| session_runtime_err!(Internal, "the running turn has no record"))?;
        let mut events: Vec<SessionEvent> = Vec::new();
        let mut opened = None;
        let mut closed = None;
        match fact {
            TurnFact::RoundStarted {
                round,
                context_bytes,
                context_turns,
            } => {
                let profile_id = record.profile_id.ok_or_else(|| {
                    session_runtime_err!(Internal, "a running turn has a profile")
                })?;
                let event = ModelCallStarted {
                    turn_id: turn,
                    round,
                    profile_id,
                    model: record.model.clone(),
                    context_bytes,
                    context_turns,
                };
                events.push(event.into());
            }
            TurnFact::BlockStarted {
                block,
                round,
                ordinal,
                kind,
            } => {
                let event = BlockStarted {
                    turn_id: turn,
                    block_id: block,
                    round,
                    ordinal,
                    kind,
                };
                events.push(event.into());
                opened = Some((block, kind));
            }
            TurnFact::BlockCompleted { block, text } => {
                let content = self
                    .place_block(text)
                    .await
                    .ok_or_else(|| session_runtime_err!(Blob, "block text could not be stored"))?;
                let event = BlockCompleted {
                    turn_id: turn,
                    block_id: block,
                    content,
                    partial: false,
                };
                events.push(event.into());
                closed = Some(block);
            }
            TurnFact::ToolCallRequested {
                tool_call,
                round,
                ordinal,
                provider_call_id,
                tool_name,
                effects,
                args,
                decision,
            } => {
                let tool_name = BoundedText::truncated(tool_name.as_str());
                let (stored_args, args_blob) = self.place_args(args.as_str()).await?;
                let event = ToolCallRequested {
                    turn_id: turn,
                    tool_call_id: tool_call,
                    round,
                    ordinal,
                    provider_call_id: BoundedText::truncated(provider_call_id.as_str()),
                    tool_name: tool_name.clone(),
                    effects,
                    args: stored_args,
                    decision,
                };
                events.push(event.into());
                if decision == ToolDecision::NeedsApproval {
                    let approval_id = session::IdSource::approval_id(&mut self.ids)
                        .map_err(|source| Error::session(source, "id minting failed"))?;
                    let event = ApprovalRequested {
                        approval_id,
                        turn_id: turn,
                        tool_call_id: tool_call,
                        tool_name,
                        effects,
                        args_preview: BoundedText::truncated(args.as_str()),
                        args: args_blob,
                        timeout_at: None,
                    };
                    events.push(event.into());
                }
            }
            TurnFact::ToolCallStarted {
                tool_call,
                attempt,
                deadline,
            } => {
                let event = ToolCallStarted {
                    turn_id: turn,
                    tool_call_id: tool_call,
                    attempt_id: attempt,
                    deadline_ms: millis(deadline),
                };
                events.push(event.into());
            }
            TurnFact::ToolCallCompleted {
                tool_call,
                status,
                outcome,
                duration,
            } => {
                // Output and diff blobs arrive with the tool registry in P4.
                let event = ToolCallCompleted {
                    turn_id: turn,
                    tool_call_id: tool_call,
                    status,
                    exit_code: outcome.exit_code(),
                    summary: BoundedText::truncated(outcome.summary()),
                    output: None,
                    output_preview: BoundedText::truncated(outcome.output_preview()),
                    output_truncated: outcome.truncated(),
                    diff: None,
                    duration_ms: duration.map(millis),
                };
                events.push(event.into());
            }
            TurnFact::RoundCompleted {
                round,
                status,
                finish_reason,
                error_class,
                usage,
                latency,
                first_event,
            } => {
                let event = ModelCallCompleted {
                    turn_id: turn,
                    round,
                    status,
                    finish_reason,
                    error_class,
                    usage,
                    latency_ms: millis(latency),
                    first_event_ms: first_event.map(millis),
                };
                events.push(event.into());
            }
        }
        Ok((events, opened, closed))
    }

    /// Commits `SteerDelivered` for every pending steer item and returns them.
    async fn deliver_steer(&mut self, _before_round: u32) -> Result<Vec<ItemId>, Error> {
        let pending: Vec<_> = self
            .session
            .queue()
            .pending_steer()
            .into_iter()
            .cloned()
            .collect();
        if pending.is_empty() {
            return Ok(Vec::new());
        }
        let mut digests = Vec::new();
        for item in &pending {
            if let Some(session::MessageSource::Payload(message)) =
                self.session.message_source(item)
            {
                digests.extend(message_digests(message));
            }
        }
        let blobs = self.lookup_blobs(&digests).await?;
        let resolve = |message: &work_queue::TurnMessage| {
            session::ResolvedMessage::resolve(message, &|digest| blobs.get(digest).cloned())
        };
        let planned = self
            .session
            .deliver_steer(now()?, &resolve, &mut self.ids)
            .map_err(|source| Error::session(source, "steer planning failed"))?;
        let delivered = delivered_items(&planned);
        self.commit(planned).await?;
        Ok(delivered)
    }

    /// Resolves the running turn's pending approval as denied (P3 has no approvals).
    async fn deny_pending_approval(&mut self) -> Result<ApprovalVerdict, Error> {
        let reason = Some(NO_APPROVALS.to_owned());
        let pending = self
            .session
            .state()
            .running()
            .and_then(|running| running.pending_approval());
        let Some(approval) = pending else {
            return Ok(ApprovalVerdict::Denied { reason });
        };
        let decision = ApprovalDecision::Deny {
            reason: Some(BoundedText::truncated(NO_APPROVALS)),
        };
        let by = Attribution {
            by: Actor::Master,
            at: now()?,
        };
        let planned = self
            .session
            .respond_approval(approval, &decision, by, None, &mut self.ids)
            .map_err(|source| Error::session(source, "approval planning failed"))?;
        self.commit(planned).await?;
        Ok(ApprovalVerdict::Denied { reason })
    }

    /// Inline arguments, or a blob plus preview; also returns the blob for the approval.
    async fn place_args(
        &self,
        json: &str,
    ) -> Result<(ArgsContent, Option<session::re_exports::BlobRef>), Error> {
        match place_args(json) {
            ContentPlacement::Inline(args) => Ok((args, None)),
            ContentPlacement::NeedsBlob { preview } => {
                let blob = self.ports.blobs.put_text(json.to_owned()).await?;
                Ok((
                    ArgsContent::Blob {
                        blob: blob.clone(),
                        preview,
                    },
                    Some(blob),
                ))
            }
        }
    }
}

type FactEvents = (
    Vec<SessionEvent>,
    Option<(BlockId, BlockKind)>,
    Option<BlockId>,
);

fn delivered_items(planned: &PlannedCommit) -> Vec<ItemId> {
    planned
        .commit()
        .queue()
        .iter()
        .filter(|write| write.mutation.change() == QueueChangeKind::Delivered)
        .map(|write| write.mutation.item().id())
        .collect()
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// Answers the engine; a fatal error also stops the actor.
fn engine_respond<T>(
    reply: oneshot::Sender<Result<T, turn_engine::Error>>,
    result: Result<T, Error>,
) -> Result<(), Error> {
    match result {
        Ok(value) => {
            let _gone = reply.send(Ok(value));
            Ok(())
        }
        Err(error) if error.is_fatal() => {
            let _gone = reply.send(Err(turn_engine::Error::port(
                "session actor failed",
                Error::unavailable(),
            )));
            Err(error)
        }
        Err(error) => {
            let _gone = reply.send(Err(turn_engine::Error::port("commit rejected", error)));
            Ok(())
        }
    }
}
