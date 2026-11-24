//! Child requests: one transaction per turn fact, acked after commit.
use crate::prelude::*;

use session::{
    BlockCompleted, BlockStarted, ModelCallCompleted, ModelCallStarted, PlannedCommit,
    SessionEvent, ToolCallRequested, ToolCallStarted,
    re_exports::{ApprovalId, BlockId, BlockKind, BoundedText, ItemId, ToolCallId, TurnId},
};
use tokio::{sync::oneshot, time::Instant};
use turn_engine::TurnFact;
use work_queue::{Actor, QueueChangeKind};

use crate::{
    SpoolKey,
    port::{ChildMessage, ChildRequest},
};

use super::{SessionActor, millis, now, turn::message_digests};

mod tool;

/// What a fact's commit changes outside the store, applied after it committed.
#[derive(Default)]
struct After {
    opened: Option<(BlockId, BlockKind)>,
    closed: Option<BlockId>,
    approval: Option<(ApprovalId, Option<Instant>)>,
    output_done: Option<ToolCallId>,
}

impl SessionActor {
    /// Serves one child message; requests of a finished turn are dropped.
    pub(super) async fn on_child(&mut self, message: ChildMessage) -> Result<(), Error> {
        match message {
            ChildMessage::Turn(turn, request) => self.on_turn_request(turn, request).await,
            ChildMessage::Prepare(step, reply) => {
                let result = self.on_prepare(step).await;
                super::run::respond(reply, result)
            }
        }
    }

    async fn on_turn_request(&mut self, turn: TurnId, request: ChildRequest) -> Result<(), Error> {
        if self.turn.as_ref().is_none_or(|child| child.turn != turn) {
            return Ok(());
        }
        match request {
            ChildRequest::Commit(fact, reply) => {
                let result = self.commit_fact(turn, *fact).await;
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
            ChildRequest::AwaitApproval(approval, reply) => {
                self.await_approval(approval, reply);
                Ok(())
            }
        }
    }

    async fn commit_fact(&mut self, turn: TurnId, fact: TurnFact) -> Result<(), Error> {
        let (events, after) = self.fact_events(turn, fact).await?;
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
        if let Some((block, kind)) = after.opened {
            self.live.open(block, turn, kind);
        }
        if let Some(block) = after.closed {
            self.live.close(block);
            self.discard_block_spool(block).await;
        }
        if let Some((approval, deadline)) = after.approval {
            self.approval_requested(approval, deadline);
        }
        if let Some(tool_call) = after.output_done {
            self.live.close_output(SpoolKey::from(tool_call));
        }
        Ok(())
    }

    /// The events of one fact, with what changes once they commit.
    async fn fact_events(
        &mut self,
        turn: TurnId,
        fact: TurnFact,
    ) -> Result<(Vec<SessionEvent>, After), Error> {
        let record = self
            .session
            .state()
            .tree()
            .turn(turn)
            .cloned()
            .ok_or_else(|| session_runtime_err!(Internal, "the running turn has no record"))?;
        let mut after = After::default();
        let event: SessionEvent = match fact {
            TurnFact::RoundStarted {
                round,
                context_bytes,
                context_turns,
            } => {
                let profile_id = record.profile_id.ok_or_else(|| {
                    session_runtime_err!(Internal, "a running turn has a profile")
                })?;
                ModelCallStarted {
                    turn_id: turn,
                    round,
                    profile_id,
                    model: record.model.clone(),
                    context_bytes,
                    context_turns,
                }
                .into()
            }
            TurnFact::BlockStarted {
                block,
                round,
                ordinal,
                kind,
            } => {
                after.opened = Some((block, kind));
                BlockStarted {
                    turn_id: turn,
                    block_id: block,
                    round,
                    ordinal,
                    kind,
                }
                .into()
            }
            TurnFact::BlockCompleted { block, text } => {
                let content = self.place_block(text).await?;
                after.closed = Some(block);
                BlockCompleted {
                    turn_id: turn,
                    block_id: block,
                    content,
                    partial: false,
                }
                .into()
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
                let (stored_args, _) = self.place_args(args.as_str()).await?;
                ToolCallRequested {
                    turn_id: turn,
                    tool_call_id: tool_call,
                    round,
                    ordinal,
                    provider_call_id: BoundedText::truncated(provider_call_id.as_str()),
                    tool_name: BoundedText::truncated(tool_name.as_str()),
                    effects,
                    args: stored_args,
                    decision,
                }
                .into()
            }
            TurnFact::ApprovalRequested {
                approval,
                tool_call,
                tool_name,
                effects,
                args,
            } => {
                let (event, deadline) = self
                    .approval_event(turn, approval, tool_call, &tool_name, effects, &args)
                    .await?;
                after.approval = Some((approval, deadline));
                event.into()
            }
            TurnFact::ToolCallStarted {
                tool_call,
                attempt,
                deadline,
            } => ToolCallStarted {
                turn_id: turn,
                tool_call_id: tool_call,
                attempt_id: attempt,
                deadline_ms: millis(deadline),
            }
            .into(),
            TurnFact::ToolCallCompleted {
                tool_call,
                status,
                outcome,
                duration,
                partial_effects,
            } => {
                after.output_done = Some(tool_call);
                self.completed_event(turn, tool_call, status, &outcome, duration, partial_effects)
                    .await?
                    .into()
            }
            TurnFact::RoundCompleted {
                round,
                status,
                finish_reason,
                error_class,
                usage,
                latency,
                first_event,
            } => ModelCallCompleted {
                turn_id: turn,
                round,
                status,
                finish_reason,
                error_class,
                usage,
                latency_ms: millis(latency),
                first_event_ms: first_event.map(millis),
            }
            .into(),
        };
        Ok((vec![event], after))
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
}

fn delivered_items(planned: &PlannedCommit) -> Vec<ItemId> {
    planned
        .commit()
        .queue()
        .iter()
        .filter(|write| write.mutation.change() == QueueChangeKind::Delivered)
        .map(|write| write.mutation.item().id())
        .collect()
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
