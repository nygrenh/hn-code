//! A session in "Plan first": a finished turn that proposed one plan, its answers and the
//! space the session uses.

use client_state::re_exports::{MessageId, ProfileId, ToolCallId};
use event_records::{
    AutoHold, Content, EventBody, ExtList, Mode as RecordMode, PlanDecided, PlanDecision,
    PlanProposed, SessionCreated, TurnFinished, TurnOrigin, TurnOutcome, TurnStarted, Usage,
    UserMessage,
};
use id_base::PlanId;
use protocol::{
    ClientBody, ContextUsageW, Corr, EndReason, ErrorDetail, Follow, Kind, Live, PlanAnswerW,
    PlanDecisionW, PlanOutcome, PlanResponded, PreconditionCurrent, Replayed, ServerBody,
    SessionEvents, SessionStatus, SubHead, SubId, Subscribed, SubscriptionEnded, SummaryHoldW,
    TokenBasisCode, UsageLevelCode, UsagePartsW, UsageWindowW, WindowSourceCode, WireActor,
    WireError,
};

use crate::fake::{Commit, Reply, Shared};
use crate::script::{ITEM, PROJECT, SESSION, STOP_ITEM, TURN, WINNER, link_chain};

pub(crate) const PLAN: PlanId = PlanId::from_bytes([60; 16]);
pub(crate) const BODY: &str = "1. Add `RetryPolicy`.\n2. Test it.";

/// How far the plan got, and how the master takes an answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Stage {
    Waiting,
    /// Put aside earlier; it can be accepted.
    Aside,
    /// Another device accepts it just before this one answers.
    Raced,
}

fn events(shared: &Shared, stage: Stage) -> Vec<EventBody> {
    let ext = ExtList::empty;
    let mut events: Vec<EventBody> = vec![
        SessionCreated {
            master_id: shared.master_id(),
            project_id: PROJECT,
            mode: RecordMode::Plan,
            default_profile_id: None,
            ext: ext(),
        }
        .into(),
        TurnStarted {
            turn_id: TURN,
            item_id: ITEM,
            parent_turn_id: None,
            supersedes_turn_id: None,
            origin: TurnOrigin::New,
            retry_of_item: None,
            profile_id: None,
            provider_kind: "openai".try_into().unwrap(),
            model: "gpt".try_into().unwrap(),
            mode: RecordMode::Plan,
            context_root_id: None,
            auto_hold: AutoHold::None,
            plan_id: None,
            ext: ext(),
        }
        .into(),
        UserMessage {
            turn_id: TURN,
            message_id: MessageId::from_bytes([23; 16]),
            content: Content::Inline("retry uploads".try_into().unwrap()),
            attachments: event_records::BoundedVec::default(),
            ext: ext(),
        }
        .into(),
        PlanProposed {
            plan_id: PLAN,
            turn_id: TURN,
            tool_call_id: ToolCallId::from_bytes([61; 16]),
            revises_plan_id: None,
            title: "Add retry".try_into().unwrap(),
            body: BODY.try_into().unwrap(),
            ext: ext(),
        }
        .into(),
        TurnFinished {
            turn_id: TURN,
            outcome: TurnOutcome::Completed,
            cut: None,
            failure_class: None,
            message: None,
            provider_detail: None,
            stop_item_id: None,
            effects: None,
            interrupt_reason: None,
            cleanup_incomplete: false,
            rounds: 1,
            usage: Usage::default(),
            active_ms: 1,
            wall_ms: 1,
            changes: None,
            ext: ext(),
        }
        .into(),
    ];
    if stage == Stage::Aside {
        events.push(
            PlanDecided {
                plan_id: PLAN,
                leaf_turn_id: TURN,
                decision: PlanDecision::Rejected,
                start: None,
                start_item_id: None,
                ext: ext(),
            }
            .into(),
        );
    }
    events
}

/// 41% of a window of 128k tokens.
fn usage() -> ContextUsageW {
    ContextUsageW {
        window: UsageWindowW::Known {
            tokens: 128_000,
            source: WindowSourceCode::CATALOGUE,
            used_percent: 41,
            summary_percent: 76,
        },
        used: 53_000,
        basis: TokenBasisCode::ADJUSTED,
        reply_reserve: 16_000,
        summary_reserve: 14_000,
        hold: SummaryHoldW::None,
        summary_at: 98_000,
        until_summary: 45_000,
        level: UsageLevelCode::PLENTY,
        cached: Some(47_000),
        parts: UsagePartsW {
            instructions: 6_000,
            root: 0,
            conversation: 38_000,
            latest_results: 9_000,
        },
        reads_from_turn_id: None,
        head_seq: 5,
        leaf_turn_id: Some(TURN),
        context_root_id: None,
        profile_id: ProfileId::from_bytes([8; 16]),
        model: String::from("gpt"),
    }
}

fn answer(shared: &Shared, stage: Stage, respond: &protocol::RespondPlan) -> ServerBody {
    assert_eq!((respond.session_id, respond.plan_id), (SESSION, PLAN));
    shared.plan_answers.lock().unwrap().push(respond.clone());
    if stage == Stage::Raced {
        let current = PreconditionCurrent::PlanDecided {
            outcome: PlanOutcome::ACCEPTED,
            by: Some(WireActor::Device(WINNER)),
        };
        return crate::queue_script::precondition(&current, "plan already decided");
    }
    let digest = format!("{:?}{:?}", respond.expected_leaf, respond.answer);
    let commit = shared.commit(respond.idempotency_key, digest);
    if commit == Commit::Conflict {
        let detail = ErrorDetail::IdempotencyConflict {
            original_kind: Kind::RESPOND_PLAN,
        };
        let error = WireError::new(&detail, "idempotency key reused", None);
        return ServerBody::WireError(error.unwrap());
    }
    let decision = match &respond.answer {
        PlanAnswerW::Accept { start, .. } => PlanDecisionW::Accepted {
            start: *start,
            item_id: STOP_ITEM,
        },
        PlanAnswerW::Reject => PlanDecisionW::Rejected,
    };
    ServerBody::PlanResponded(PlanResponded {
        plan_id: PLAN,
        decision,
        replayed: if commit == Commit::Replay {
            Replayed::Yes
        } else {
            Replayed::No
        },
    })
}

/// Answers what this session changes; `None` for every other request.
pub(crate) fn respond(
    shared: &Shared,
    stage: Stage,
    (corr, sub): (Corr, SubId),
    body: &ClientBody,
) -> Option<Vec<Reply>> {
    match body {
        ClientBody::RespondPlan(respond) => {
            Some(vec![(corr, SubId(0), answer(shared, stage, respond))])
        }
        ClientBody::GetSession(_) => {
            let mut answers = crate::queue_script::respond(shared, corr, body)?;
            for (_, _, body) in &mut answers {
                if let ServerBody::SessionDetail(detail) = body {
                    detail.active_leaf = Some(TURN);
                    detail.context = Some(usage());
                }
            }
            Some(answers)
        }
        ClientBody::SubscribeSession(subscribe) => {
            let mut events = link_chain(events(shared, stage));
            let head = events.last().map_or(0, |event| event.seq);
            events.retain(|event| event.seq > subscribe.from.after_seq);
            let mut replies = vec![(
                corr,
                SubId(0),
                ServerBody::Subscribed(Subscribed {
                    head: SubHead::Session {
                        head_seq: head,
                        head_hash: None,
                        status: SessionStatus::IDLE,
                    },
                }),
            )];
            if !events.is_empty() {
                let events = ServerBody::SessionEvents(SessionEvents { events });
                replies.push((Corr(0), sub, events));
            }
            let end = if subscribe.follow == Follow::ReplayOnly {
                ServerBody::SubscriptionEnded(SubscriptionEnded {
                    reason: EndReason::REPLAY_COMPLETE,
                })
            } else {
                ServerBody::Live(Live { next: head + 1 })
            };
            replies.push((Corr(0), sub, end));
            Some(replies)
        }
        _ => None,
    }
}
