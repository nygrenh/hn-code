//! A session whose next request waits for the choice of who writes a summary.

use client_state::re_exports::{ProfileId, ServerAddress, SummaryChoiceId};
use event_records::{
    ChoiceEvidence, ChoiceModel, ChoiceOutcome, EventBody, ExtList, SummaryChoiceAsked,
    SummaryChoiceResolved,
};
use protocol::{
    Archived, Availability, ChoiceEvidenceCode, ChoiceModelW, ChoiceWorkCode, ClientBody, Corr,
    ItemKind, ItemState, ItemStateW, Kind, Live, Mode, ModelUnusableCode, Page,
    PreconditionCurrent, QueueItemEdited, QueuePage, Replayed, ServerBody, SessionEvents,
    SessionFlags, SessionStatus, SessionStatusPush, SetQueueItemOptions, SubHead, SubId,
    Subscribed, SummariseItem, SummaryChoiceInfo, SummaryChoiceResponded, SummaryChoiceStateW,
    SummaryCostW, SummaryForecastW, SummaryMethodCode, SummaryWriterCode, TurnOverrides, WireActor,
    WireError, WorkItemDetail, WorkItemPayload, WriterOutlookW,
};

use crate::fake::{Commit, Reply, Shared};
use crate::script::{TURN, WINNER, link_chain};
use crate::summaries_script::{ASKED, Writes, asked, base, written};

pub(crate) const CHOICE: SummaryChoiceId = SummaryChoiceId::from_bytes([80; 16]);

/// How the question goes on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Stage {
    Waiting,
    /// The previous model lost its key.
    KeyMissing,
    /// Another device answers just before this one.
    Raced,
    /// A request for a summary waits, not a message.
    Request,
    /// It is answered while a waiting command reads it, and the summary is written.
    Settled,
}

fn events(shared: &Shared) -> Vec<EventBody> {
    let model = |byte, name: &str| ChoiceModel {
        profile_id: ProfileId::from_bytes([byte; 16]),
        provider_kind: "openrouter".try_into().unwrap(),
        model: name.try_into().unwrap(),
    };
    let mut events = base(shared);
    events.push(
        SummaryChoiceAsked {
            choice_id: CHOICE,
            item_id: ASKED,
            leaf_turn_id: TURN,
            base_root_id: None,
            old: model(1, "large"),
            new: model(2, "small"),
            conversation_tokens: 210_000,
            limit_tokens: 28_000,
            evidence: ChoiceEvidence::Estimated,
            ext: ExtList::empty(),
        }
        .into(),
    );
    events
}

fn info(stage: Stage, answered: bool) -> SummaryChoiceInfo {
    let model = |byte, name: &str| ChoiceModelW {
        profile_id: ProfileId::from_bytes([byte; 16]),
        provider_kind: String::from("openrouter"),
        model: name.to_owned(),
    };
    let ready = |url: &str, method, requests, cost| WriterOutlookW::Ready {
        server: ServerAddress::of_url(url).unwrap(),
        forecast: SummaryForecastW {
            method,
            requests,
            input_tokens: 210_000,
            output_tokens: 4_000,
            cost,
        },
    };
    let state = match stage {
        Stage::Raced if answered => SummaryChoiceStateW::Answered {
            writer: SummaryWriterCode::NEW,
            by: WireActor::Device(WINNER),
        },
        Stage::Settled => SummaryChoiceStateW::Answered {
            writer: SummaryWriterCode::OLD,
            by: WireActor::Device(WINNER),
        },
        Stage::Waiting | Stage::KeyMissing | Stage::Raced | Stage::Request => {
            SummaryChoiceStateW::Open {
                work: if stage == Stage::Request {
                    ChoiceWorkCode::SUMMARY
                } else {
                    ChoiceWorkCode::MESSAGE
                },
                old: if stage == Stage::KeyMissing {
                    WriterOutlookW::Unusable {
                        reason: ModelUnusableCode::SECRET_MISSING,
                        model: None,
                    }
                } else {
                    let cost = SummaryCostW::UpTo(630_000_000_000);
                    ready("https://openrouter.ai", SummaryMethodCode::WHOLE, 1, cost)
                },
                new: ready(
                    "http://localhost:8080",
                    SummaryMethodCode::TRANSCRIPT,
                    9,
                    SummaryCostW::NoCharge,
                ),
            }
        }
    };
    SummaryChoiceInfo {
        choice_id: CHOICE,
        item_id: ASKED,
        leaf_turn_id: TURN,
        old: model(1, "large"),
        new: model(2, "small"),
        conversation_tokens: 210_000,
        limit_tokens: 28_000,
        evidence: ChoiceEvidenceCode::ESTIMATED,
        state,
    }
}

/// The waiting request; a message unless a summary was asked for.
fn queued(kind: ItemKind) -> protocol::WorkItemSummary {
    let mut item = asked(kind, None);
    item.state = ItemStateW {
        state: ItemState::QUEUED,
        outcome: None,
    };
    item
}

/// Gives the waiting message to another model; it came too late when the question was answered.
fn change_model(shared: &Shared, stage: Stage, change: &SetQueueItemOptions) -> ServerBody {
    let mut item = queued(ItemKind::TURN);
    assert_eq!((change.item_id, change.delivery), (ASKED, None));
    assert_eq!(change.expected_revision, item.revision);
    let overrides = change.overrides.expect("the overrides change");
    assert_eq!(overrides.profile, Some(ProfileId::from_bytes([1; 16])));
    assert_eq!(overrides.mode, Some(Mode::ASK), "it is kept");
    if stage == Stage::Raced {
        shared.summaries.lock().unwrap().answered = true;
        item.state.state = ItemState::RUNNING;
        let current = PreconditionCurrent::ItemState(item.state);
        return crate::queue_script::precondition(&current, "the item is not queued any more");
    }
    item.revision += 1;
    item.overrides = Some(overrides);
    ServerBody::QueueItemEdited(QueueItemEdited {
        item,
        queue_change_seq: 7,
        replayed: Replayed::No,
    })
}

fn respond_choice(
    shared: &Shared,
    stage: Stage,
    respond: &protocol::RespondSummaryChoice,
) -> ServerBody {
    assert_eq!(respond.choice_id, CHOICE);
    if stage == Stage::Raced {
        let current = PreconditionCurrent::SummaryChoiceAnswered {
            writer: SummaryWriterCode::NEW,
            by: WireActor::Device(WINNER),
        };
        return crate::queue_script::precondition(&current, "the question was answered before");
    }
    let commit = shared.commit(respond.idempotency_key, format!("{:?}", respond.writer));
    if commit == Commit::Conflict {
        let detail = protocol::ErrorDetail::IdempotencyConflict {
            original_kind: Kind::RESPOND_SUMMARY_CHOICE,
        };
        let error = WireError::new(&detail, "idempotency key reused", None);
        return ServerBody::WireError(error.unwrap());
    }
    ServerBody::SummaryChoiceResponded(SummaryChoiceResponded {
        choice_id: CHOICE,
        writer: respond.writer,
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
    let reply = |body| Some(vec![(corr, SubId(0), body)]);
    let enqueued = |kind| {
        ServerBody::Enqueued(protocol::Enqueued {
            item: queued(kind),
            queue_change_seq: 6,
            replayed: Replayed::No,
        })
    };
    match body {
        ClientBody::EnqueueTurn(_) => reply(enqueued(ItemKind::TURN)),
        ClientBody::EnqueueSummarise(_) => reply(enqueued(ItemKind::SUMMARISE)),
        ClientBody::GetWorkItem(_) => reply(ServerBody::WorkItemDetail(WorkItemDetail {
            item: queued(ItemKind::SUMMARISE),
            payload: WorkItemPayload::Summarise(SummariseItem { focus: None })
                .to_open()
                .unwrap(),
            attempts: Vec::new(),
            linked: Vec::new(),
        })),
        ClientBody::ListQueue(_) => {
            let mut message = queued(ItemKind::TURN);
            message.overrides = Some(TurnOverrides {
                profile: None,
                mode: Some(Mode::ASK),
            });
            reply(ServerBody::QueuePage(QueuePage {
                items: vec![message],
                queue_change_seq: 6,
                page: Page::Last,
            }))
        }
        ClientBody::SetQueueItemOptions(change) => reply(change_model(shared, stage, change)),
        ClientBody::RespondSummaryChoice(answer) => reply(respond_choice(shared, stage, answer)),
        ClientBody::ReadSummaryChoice(read) => {
            assert_eq!(read.choice_id, CHOICE);
            let answered = shared.summaries.lock().unwrap().answered;
            let mut replies = reply(ServerBody::SummaryChoiceInfo(info(stage, answered)))?;
            let follower = shared.summaries.lock().unwrap().follower;
            if let Some(follower) = follower.filter(|_| stage == Stage::Settled) {
                let mut all = events(shared);
                let from = all.len();
                let ended = SummaryChoiceResolved {
                    choice_id: CHOICE,
                    outcome: ChoiceOutcome::Old,
                    ext: ExtList::empty(),
                };
                all.push(ended.into());
                all.extend(written(None, Writes::Summary));
                let events = link_chain(all).split_off(from);
                let events = ServerBody::SessionEvents(SessionEvents { events });
                replies.push((Corr(0), follower, events));
            }
            Some(replies)
        }
        ClientBody::SubscribeSession(subscribe) => {
            shared.summaries.lock().unwrap().follower = Some(sub);
            let mut events = link_chain(events(shared));
            let head_seq = events.last().map_or(0, |event| event.seq);
            events.retain(|event| event.seq > subscribe.from.after_seq);
            let status = SessionStatus::AWAITING_CHOICE;
            let subscribed = ServerBody::Subscribed(Subscribed {
                head: SubHead::Session {
                    head_seq,
                    head_hash: None,
                    status,
                },
            });
            let push = ServerBody::SessionStatusPush(SessionStatusPush {
                status,
                pending_approvals: 0,
                oldest_approval: None,
                waiting_plan: None,
                open_choice: Some(CHOICE),
                flags: SessionFlags {
                    archived: Archived::No,
                    unavailable: Availability::Ok,
                },
                head_seq,
            });
            let mut replies = vec![(corr, SubId(0), subscribed), (Corr(0), sub, push)];
            if !events.is_empty() {
                let events = ServerBody::SessionEvents(SessionEvents { events });
                replies.push((Corr(0), sub, events));
            }
            let live = ServerBody::Live(Live { next: head_seq + 1 });
            replies.push((Corr(0), sub, live));
            Some(replies)
        }
        _ => None,
    }
}
