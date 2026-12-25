//! A session with one finished response that the master summarises, or refuses to.

use client_state::re_exports::{ItemId, MessageId, ProfileId};
use event_records::{
    AutoHold, Content, ContextRootCreated, ContextRootSelected, ContextSeed, ContextSummaryFailed,
    ContextSummaryStarted, EventBody, ExtList, FailureClass as RecordClass, Mode as RecordMode,
    SessionCreated, SummaryCause, SummaryFailure, SummaryMethod, SummarySeed, TurnFinished,
    TurnOrigin, TurnOutcome, TurnStarted, Usage, UserMessage, re_exports::PicoUsd,
};
use id_base::{ContextRootId, SummaryId};
use protocol::{
    ClientBody, Corr, FailureClass, Follow, ItemKind, ItemState, ItemStateW, Live, OutcomeW,
    Replayed, SelectContextRootItem, ServerBody, SessionEvents, SessionStatus, SubHead, SubId,
    Subscribed, SummariseItem, WorkItemDetail, WorkItemPayload, WorkItemSummary,
};

use crate::fake::{Commit, Reply, Shared};
use crate::script::{ITEM, PROJECT, TURN, item, link_chain};

pub(crate) const TEXT: &str = "## Goal\nA parser.";
pub(crate) const ASKED: ItemId = ItemId::from_bytes([70; 16]);
const RUN: SummaryId = SummaryId::from_bytes([71; 16]);
const ROOT: ContextRootId = ContextRootId::from_bytes([72; 16]);
pub(crate) const REFUSAL: &str = "There is nothing new to summarise. Try again later.";

/// What the master makes of a request for a summary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Writes {
    Summary,
    Nothing,
    Failure,
}

/// The session as this fake holds it.
#[derive(Debug, Default)]
pub(crate) struct Session {
    /// Another device answered the question which model writes.
    pub(crate) answered: bool,
    events: Vec<EventBody>,
    pub(crate) follower: Option<SubId>,
    /// The last item asked for.
    asked: Option<WorkItemSummary>,
    pub(crate) focus: Vec<Option<String>>,
}

pub(crate) fn base(shared: &Shared) -> Vec<EventBody> {
    let ext = ExtList::empty;
    vec![
        SessionCreated {
            master_id: shared.master_id(),
            project_id: PROJECT,
            mode: RecordMode::Agent,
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
            mode: RecordMode::Agent,
            context_root_id: None,
            auto_hold: AutoHold::None,
            plan_id: None,
            ext: ext(),
        }
        .into(),
        UserMessage {
            turn_id: TURN,
            message_id: MessageId::from_bytes([23; 16]),
            content: Content::Inline("write a parser".try_into().unwrap()),
            attachments: event_records::BoundedVec::default(),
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
    ]
}

fn usage() -> Usage {
    Usage {
        cost: Some(PicoUsd::from_pico(30_000_000_000)),
        ..Usage::default()
    }
}

pub(crate) fn written(focus: Option<&str>, writes: Writes) -> [EventBody; 2] {
    let started = ContextSummaryStarted {
        summary_id: RUN,
        item_id: ASKED,
        at_turn_id: TURN,
        before_round: None,
        cause: SummaryCause::Command,
        focus: focus.map(|focus| focus.try_into().unwrap()),
        choice_id: None,
        prompt_version: 1,
        profile_id: ProfileId::from_bytes([8; 16]),
        provider_kind: "openai".try_into().unwrap(),
        model: "gpt".try_into().unwrap(),
        tokens_before: 99_000,
        ext: ExtList::empty(),
    };
    let ended = if writes == Writes::Failure {
        ContextSummaryFailed {
            summary_id: RUN,
            failure: SummaryFailure::Model(RecordClass::ProviderTimeout),
            message: None,
            method: Some(SummaryMethod::Whole),
            requests: 1,
            usage: Usage::default(),
            latency_ms: 5,
            ext: ExtList::empty(),
        }
        .into()
    } else {
        ContextRootCreated {
            root_id: ROOT,
            previous_root_id: None,
            at_turn_id: TURN,
            before_round: None,
            anchor_turn_id: TURN,
            anchor_round: Some(1),
            seed: ContextSeed::Summary(Box::new(SummarySeed {
                summary_id: RUN,
                content: Content::Inline(TEXT.try_into().unwrap()),
                method: SummaryMethod::Whole,
                requests: 1,
                usage: usage(),
                served_model: None,
                served_provider: None,
                latency_ms: 40,
            })),
            plan_id: None,
            kept_messages: event_records::BoundedVec::default(),
            ext: ExtList::empty(),
        }
        .into()
    };
    [started.into(), ended]
}

pub(crate) fn asked(kind: ItemKind, refusal: Option<&str>) -> WorkItemSummary {
    let mut asked = item();
    asked.item_id = ASKED;
    asked.kind = kind;
    asked.delivery = None;
    asked.preview.clear();
    asked.state = ItemStateW {
        state: refusal.map_or(ItemState::SUCCEEDED, |_| ItemState::FAILED),
        outcome: refusal.map(|message| OutcomeW {
            class: FailureClass::REJECTED,
            by: None,
            effects: None,
            message: message.to_owned(),
        }),
    };
    asked
}

/// Takes one change: its events and the item it became.
fn change(shared: &Shared, writes: Writes, body: &ClientBody) -> Option<(Commit, Vec<EventBody>)> {
    let mut session = shared.summaries.lock().unwrap();
    let (commit, events, item) = match body {
        ClientBody::EnqueueSummarise(ask) => {
            let focus = ask.item.focus.clone();
            let commit = shared.commit(ask.idempotency_key, format!("{focus:?}"));
            let refused = writes == Writes::Nothing;
            let events = if refused {
                Vec::new()
            } else {
                written(focus.as_deref(), writes).to_vec()
            };
            session.focus.push(focus);
            let refusal = refused.then_some(REFUSAL);
            (commit, events, asked(ItemKind::SUMMARISE, refusal))
        }
        ClientBody::EnqueueSelectContextRoot(ask) => {
            let digest = format!("{:?}", ask.item.context_root_id);
            let commit = shared.commit(ask.idempotency_key, digest);
            let selected = ContextRootSelected {
                turn_id: ask.item.turn_id,
                root_id: ask.item.context_root_id,
                hold: AutoHold::UntilFull,
                item_id: ASKED,
                ext: ExtList::empty(),
            };
            let item = asked(ItemKind::SELECT_CONTEXT_ROOT, None);
            (commit, vec![selected.into()], item)
        }
        _ => return None,
    };
    session.asked = Some(item);
    let events = if commit == Commit::First {
        events
    } else {
        Vec::new()
    };
    Some((commit, events))
}

pub(crate) fn respond(
    shared: &Shared,
    writes: Writes,
    (corr, sub): (Corr, SubId),
    body: &ClientBody,
) -> Option<Vec<Reply>> {
    if let Some((commit, new)) = change(shared, writes, body) {
        let mut session = shared.summaries.lock().unwrap();
        let answer = ServerBody::Enqueued(protocol::Enqueued {
            item: session.asked.clone()?,
            queue_change_seq: 6,
            replayed: if commit == Commit::Replay {
                Replayed::Yes
            } else {
                Replayed::No
            },
        });
        let from = session.events.len();
        session.events.extend(new);
        let events = link_chain(session.events.clone()).split_off(from);
        let mut replies = vec![(corr, SubId(0), answer)];
        if let Some(follower) = session.follower.filter(|_| !events.is_empty()) {
            let events = ServerBody::SessionEvents(SessionEvents { events });
            replies.push((Corr(0), follower, events));
        }
        return Some(replies);
    }
    let mut session = shared.summaries.lock().unwrap();
    match body {
        ClientBody::GetWorkItem(_) => {
            let item = session.asked.clone()?;
            let payload = if item.kind == ItemKind::SUMMARISE {
                WorkItemPayload::Summarise(SummariseItem { focus: None })
            } else {
                WorkItemPayload::SelectContextRoot(SelectContextRootItem {
                    turn_id: TURN,
                    context_root_id: None,
                })
            };
            let detail = WorkItemDetail {
                item,
                payload: payload.to_open().unwrap(),
                attempts: Vec::new(),
                linked: Vec::new(),
            };
            Some(vec![(corr, SubId(0), ServerBody::WorkItemDetail(detail))])
        }
        ClientBody::SubscribeSession(subscribe) if subscribe.follow == Follow::Live => {
            if session.events.is_empty() {
                session.events = base(shared);
            }
            session.follower = Some(sub);
            let mut events = link_chain(session.events.clone());
            let head = events.last().map_or(0, |event| event.seq);
            events.retain(|event| event.seq > subscribe.from.after_seq);
            let subscribed = ServerBody::Subscribed(Subscribed {
                head: SubHead::Session {
                    head_seq: head,
                    head_hash: None,
                    status: SessionStatus::IDLE,
                },
            });
            let mut replies = vec![(corr, SubId(0), subscribed)];
            if !events.is_empty() {
                let events = ServerBody::SessionEvents(SessionEvents { events });
                replies.push((Corr(0), sub, events));
            }
            replies.push((Corr(0), sub, ServerBody::Live(Live { next: head + 1 })));
            Some(replies)
        }
        _ => None,
    }
}
