//! `hn-code-client-runtime` against this endpoint for the question which model writes a summary:
//! what a client is shown, the race of two clients, and bad answers.

use agent::{ModelEvent, TokenUsage};
use client_runtime::re_exports::{
    ClientConfig,
    view::{
        Actor, ApprovalTimeoutChange, ChoiceEnd, ChoiceStanding, Delivery, DeltaPreference,
        FollowMode, Intent, IntentReply, Mutation, ProfileChange, Q, ReadRequest, SessionStatus,
        SummaryState, SummaryWriter, TurnOverrides, TurnState, WriterOutlook,
    },
};
use id_base::{ProfileId, SessionId, SummaryChoiceId};
use protocol::{
    AddProfile, AttentionState, ChoiceEvidenceCode, ClientBody, ContextWindowW, ErrorCode,
    ErrorDetail, NotFoundEntity, PreconditionCurrent, ProfileParamsW, ProviderKindCode,
    ReadSummaryChoice, Replayed, RespondSummaryChoice, ServerBody, SummaryChoiceInfo,
    SummaryChoiceStateW, SummaryWriterCode, WindowSourceCode, WireActor, WireCodec, WireError,
};

use crate::{
    approvals::{attention, state},
    client::{Client, error},
    e2e::{Connected, completed, session_view},
    fixture::{Master, Step, bounded, finish, start_block, text, text_round},
    key,
};

const SUMMARY: &str = "## Goal\nTidy.\n## What the user asked for\nTidying.\n## Decisions\nNone\n\
## State of the work\nHalf done.\n## Files\na.rs\n## Open steps\nThe rest.\n## Useful results\nNone";

async fn mutate(connected: &mut Connected, mutation: Mutation) -> IntentReply {
    let intent = connected.handle.intent(Intent::Mutate(mutation)).unwrap();
    completed(&mut connected.events, intent).await
}

/// A reply from a model that counted a long request.
fn long_round() -> Vec<Step> {
    let usage = ModelEvent::Usage(TokenUsage {
        input: 9_000,
        output: 5,
        ..TokenUsage::default()
    });
    let mut steps = vec![start_block(), text("noted"), Step::Event(usage)];
    steps.extend(finish().into_iter().skip(1));
    steps
}

async fn small_profile(client: &mut Client) -> ProfileId {
    let add = AddProfile {
        name: String::from("small"),
        provider_kind: ProviderKindCode::OPENAI,
        model: String::from("small-model"),
        base_url: None,
        params: ProfileParamsW {
            context_window: Some(ContextWindowW {
                tokens: 4_000,
                source: WindowSourceCode::USER,
            }),
            ..ProfileParamsW::default()
        },
        openrouter: None,
        secret: None,
        idempotency_key: key(),
    };
    match client.request(ClientBody::AddProfile(add)).await {
        ServerBody::ProfileUpdated(updated) => updated.profile.profile_id,
        other => panic!("profile not added: {other:?}"),
    }
}

/// Talks with one model, moves to a small one, and asks for a summary.
async fn asked(connected: &mut Connected, master: &Master, small: ProfileId) -> Q<SessionId> {
    let shown = connected.session(master).await;
    let open = Intent::OpenSession {
        session: shown,
        deltas: DeltaPreference::On,
        follow: FollowMode::Live,
    };
    connected.handle.intent(open).unwrap();
    for turns in 1..=3 {
        master.factory.provider.push(long_round());
        let send = Mutation::SendTurn {
            session: shown,
            markdown: "words to read ".repeat(600),
            overrides: TurnOverrides::default(),
            delivery: Delivery::NextTurn,
        };
        mutate(connected, send).await;
        session_view(&mut connected.handle, shown, |view| {
            let mut all = view.turns.iter();
            view.turns.len() == turns && all.all(|it| matches!(it.state, TurnState::Finished(_)))
        })
        .await;
    }
    let switch = Mutation::SetPolicy {
        session: shown,
        mode: None,
        default_profile: ProfileChange::Set(small),
        add_rules: Vec::new(),
        remove_rules: Vec::new(),
        approval_timeout: ApprovalTimeoutChange::Keep,
    };
    mutate(connected, switch).await;
    let summarise = Mutation::Summarise {
        session: shown,
        focus: None,
    };
    mutate(connected, summarise).await;
    shown
}

fn refusal(error: &WireError) -> PreconditionCurrent {
    assert_eq!(error.code, ErrorCode::PRECONDITION_FAILED);
    let Some(ErrorDetail::PreconditionFailed { current }) = error.detail().unwrap() else {
        panic!("expected precondition_failed, got {error:?}");
    };
    PreconditionCurrent::from_open(&current)
        .unwrap()
        .expect("a known state")
}

async fn read(client: &mut Client, session: SessionId, choice: SummaryChoiceId) -> ServerBody {
    let read = ReadSummaryChoice {
        session_id: session,
        choice_id: choice,
    };
    client.request(ClientBody::ReadSummaryChoice(read)).await
}

fn info(body: ServerBody) -> SummaryChoiceInfo {
    match body {
        ServerBody::SummaryChoiceInfo(info) => info,
        other => panic!("not a question: {other:?}"),
    }
}

/// Answers that cannot be taken: an unknown writer and an unknown question.
async fn bad_requests(client: &mut Client, good: RespondSummaryChoice) {
    let mut bad = good;
    bad.writer = SummaryWriterCode::new(9);
    let refused = error(client.request(ClientBody::RespondSummaryChoice(bad)).await);
    assert!(matches!(
        refused.detail().unwrap(),
        Some(ErrorDetail::InvalidRequest { field, .. }) if field == "writer"
    ));
    let mut elsewhere = good;
    elsewhere.choice_id = SummaryChoiceId::from_bytes([9; 16]);
    elsewhere.idempotency_key = key();
    let answer = client.request(ClientBody::RespondSummaryChoice(elsewhere));
    let refused = [
        error(answer.await),
        error(read(client, good.session_id, elsewhere.choice_id).await),
    ];
    for refused in refused {
        let entity = NotFoundEntity::SUMMARY_CHOICE;
        assert_eq!(
            refused.detail().unwrap(),
            Some(ErrorDetail::NotFound { entity })
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_first_answer_wins_and_every_client_sees_whose_it_was() {
    bounded(async {
        let master = Master::start().await;
        let mut other = Client::paired(&master, WireCodec::Json).await;
        let small = small_profile(&mut other).await;
        let mut connected = Connected::start(&master, ClientConfig::default()).await;
        let shown = asked(&mut connected, &master, small).await;
        session_view(&mut connected.handle, shown, |view| {
            view.status == SessionStatus::AwaitingChoice
                && view.choices.waiting.is_some()
                && view.choices.open().map(|it| it.question.id) == view.choices.waiting
        })
        .await;
        let view = connected.handle.snapshot().session(shown).unwrap().clone();
        let choice = view.choices.waiting.unwrap();
        let sent = master.factory.provider.user_texts().len();

        // What the answers mean is read when it is shown.
        let query = Intent::Read(ReadRequest::ReadSummaryChoice {
            session: shown,
            choice,
        });
        let query = connected.handle.intent(query).unwrap();
        let reply = completed(&mut connected.events, query).await;
        let IntentReply::SummaryChoice(question) = reply else {
            panic!("expected the question, got {reply:?}");
        };
        assert_eq!(question.question.old.model, "fake-model");
        assert_eq!(question.question.new.model, "small-model");
        assert!(matches!(
            question.standing,
            ChoiceStanding::Open {
                old: WriterOutlook::Ready { .. },
                ..
            }
        ));

        // The other client has it from the list of what waits.
        let session = *shown.id();
        let waits = attention(&mut other, None).await;
        assert!(waits.iter().any(|entry| matches!(
            state(entry),
            AttentionState::AwaitingChoice { choice_id, new_model, .. }
                if choice_id == choice && new_model == "small-model"
        )));
        let answer = RespondSummaryChoice {
            session_id: session,
            choice_id: choice,
            writer: SummaryWriterCode::OLD,
            idempotency_key: key(),
        };
        bad_requests(&mut other, answer).await;
        let seen = info(read(&mut other, session, choice).await);
        assert_eq!(seen.evidence, ChoiceEvidenceCode::ESTIMATED);
        assert!(matches!(seen.state, SummaryChoiceStateW::Open { .. }));
        assert_eq!(master.factory.provider.user_texts().len(), sent);

        master.factory.provider.push(text_round(SUMMARY));
        for replayed in [Replayed::No, Replayed::Yes] {
            let body = other
                .request(ClientBody::RespondSummaryChoice(answer))
                .await;
            let ServerBody::SummaryChoiceResponded(taken) = body else {
                panic!("not answered: {body:?}");
            };
            assert_eq!(
                (taken.writer, taken.replayed),
                (SummaryWriterCode::OLD, replayed)
            );
        }
        let late = RespondSummaryChoice {
            writer: SummaryWriterCode::NEW,
            idempotency_key: key(),
            ..answer
        };
        let late = error(other.request(ClientBody::RespondSummaryChoice(late)).await);
        let PreconditionCurrent::SummaryChoiceAnswered {
            writer: SummaryWriterCode::OLD,
            by: WireActor::Device(by),
        } = refusal(&late)
        else {
            panic!("expected the first answer, got {late:?}");
        };

        let end = ChoiceEnd::Answered {
            writer: SummaryWriter::Old,
            by: Actor::Device(by),
        };
        session_view(&mut connected.handle, shown, |view| {
            let ended = view.choices.get(choice).and_then(|it| it.ended);
            let mut runs = view.summaries.runs.iter();
            ended.is_some_and(|it| it.end == end)
                && view.choices.waiting.is_none()
                && runs.any(|run| matches!(run.state, SummaryState::Written { .. }))
        })
        .await;
        let closed = info(read(&mut other, session, choice).await);
        assert_eq!(
            closed.state,
            SummaryChoiceStateW::Answered {
                writer: SummaryWriterCode::OLD,
                by: WireActor::Device(by),
            }
        );
        connected.stop().await;
        master.stop().await;
    })
    .await;
}
