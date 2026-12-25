//! The question which model writes a summary, through the actor: who is asked, what waits
//! meanwhile, and what ends it.
use crate::prelude::*;

use std::time::Duration;

use session::{
    ChoiceEnd, ChoiceEvidence, SessionEvent, SessionStatus, SummaryChoiceAsked, SummaryFailure,
    SummaryMethod, SummaryWriter, WithdrawnReason,
    re_exports::{Actor, DeviceId, IdempotencyKey, ItemId, ProfileId, SummaryChoiceId},
};
use tokio::time::{sleep, timeout};
use turn_engine::{ContextBudget, WindowSource};
use work_queue::{
    EditCommand, ItemPayload, ItemState, MoveTo, ProfileChoice, SetPolicy, StateKind, StopScope,
    TimeoutChoice, TurnPayload,
};

use super::{
    branches::{try_submit, turn_lane},
    edits::{edit, stop_running},
    fixtures::{
        FakeProfile, Harness, Step, WAIT, device, enqueue, events, idempotency_key, text_round,
        wait_calls,
    },
    stop::stop,
    summaries::{SUMMARY, ended, failed, failures, opening, roots, starts, summarise, talked},
    waits::occupy,
    workspace::{execute, submit},
};
use crate::{
    ChoiceState, EnqueueRequest, ErrorKind, ModelUnusable, RespondSummaryChoiceRequest,
    RuntimeEntity, SessionHandle, SummaryChoiceResponded, WriterOutlook, WriterOutlooks,
};

mod crash;
mod messages;

pub(super) const SMALL: ProfileId = ProfileId::from_bytes([61; 16]);
const SMALL_INPUT: u64 = 4_000;

pub(super) fn small_budget() -> ContextBudget {
    ContextBudget::of_window(4_500, WindowSource::User, SMALL_INPUT)
}

/// The next request goes to `profile`.
pub(super) async fn switch(harness: &Harness, handle: &SessionHandle, profile: ProfileId) {
    let change = SetPolicy::new(
        None,
        ProfileChoice::Set(profile),
        TimeoutChoice::Keep,
        Vec::new(),
    );
    let change = turn_lane(TurnPayload::SetPolicy(change.expect("a change")));
    let item = try_submit(handle, change).await.expect("queued");
    assert_eq!(ended(harness, item).await, ItemState::Succeeded);
}

/// A long conversation, then a switch to a model it does not fit.
async fn switched(after: Vec<Vec<Step>>) -> (Harness, SessionHandle, ProfileId) {
    let (harness, handle, _) = talked(after).await;
    let old = handle.index_updates().current().summary.default_profile_id;
    harness
        .models
        .set(SMALL, FakeProfile::Model("small", small_budget()));
    switch(&harness, &handle, SMALL).await;
    (harness, handle, old.expect("a profile"))
}

/// Waits for an open question other than `before`.
async fn next_question(handle: &SessionHandle, before: Option<SummaryChoiceId>) -> SummaryChoiceId {
    let found = async {
        loop {
            let status = handle.status().current();
            assert_eq!(
                status.status == SessionStatus::AwaitingChoice,
                status.pending_choice.is_some()
            );
            match status.pending_choice {
                Some(choice) if Some(choice) != before => return choice,
                _ => sleep(Duration::from_millis(5)).await,
            }
        }
    };
    timeout(WAIT, found).await.expect("asked in time")
}

pub(super) async fn question(handle: &SessionHandle) -> SummaryChoiceId {
    next_question(handle, None).await
}

async fn answer_as(
    handle: &SessionHandle,
    choice: SummaryChoiceId,
    writer: SummaryWriter,
    by: Actor,
    key: IdempotencyKey,
) -> Result<SummaryChoiceResponded, Error> {
    let request = RespondSummaryChoiceRequest {
        choice,
        writer,
        by,
        key,
    };
    timeout(WAIT, handle.respond_summary_choice(request))
        .await
        .expect("answered in time")
}

pub(super) async fn answer(handle: &SessionHandle, choice: SummaryChoiceId, writer: SummaryWriter) {
    let answered = answer_as(handle, choice, writer, device(), idempotency_key()).await;
    assert_eq!(
        answered.expect("answered"),
        SummaryChoiceResponded {
            choice,
            writer,
            replayed: false
        }
    );
}

async fn asked(handle: &SessionHandle) -> Vec<SummaryChoiceAsked> {
    let events = events(handle).await;
    let asked = events.into_iter().filter_map(|event| match event {
        SessionEvent::SummaryChoiceAsked(asked) => Some(*asked),
        _ => None,
    });
    asked.collect()
}

async fn end_of(handle: &SessionHandle, choice: SummaryChoiceId) -> Option<ChoiceEnd> {
    let events = events(handle).await;
    events.iter().find_map(|event| match event {
        SessionEvent::SummaryChoiceResolved(end) if end.choice_id == choice => Some(end.end),
        _ => None,
    })
}

fn withdrawn(reason: WithdrawnReason) -> Option<ChoiceEnd> {
    Some(ChoiceEnd::Withdrawn(reason))
}

/// The models that wrote, or tried to write, a summary.
async fn writers(handle: &SessionHandle) -> Vec<String> {
    let events = events(handle).await;
    let writers = events.iter().filter_map(|event| match event {
        SessionEvent::ContextSummaryStarted(run) => Some(run.writer.model.as_str().to_owned()),
        _ => None,
    });
    writers.collect()
}

/// Gives the actor time to do what it must not do.
async fn settle() {
    sleep(Duration::from_millis(100)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_command_waits_and_holds_nothing_others_need() {
    let after = vec![text_round(SUMMARY), text_round("done")];
    let (harness, handle, old) = switched(after).await;
    let item = summarise(&handle, None).await;
    let choice = question(&handle).await;
    let behind = enqueue(&handle, "go on").await;
    let [asked] = &asked(&handle).await[..] else {
        panic!("one question");
    };
    assert_eq!((asked.choice_id, asked.item_id), (choice, item));
    assert_eq!(asked.question.old.profile_id, old);
    assert_eq!(asked.question.new.profile_id, SMALL);
    assert_eq!(asked.size.evidence, ChoiceEvidence::Estimated);
    assert_eq!(asked.size.limit_tokens, SMALL_INPUT);
    assert!(asked.size.conversation_tokens > SMALL_INPUT);

    // Every permit is free, the folder too, and other lanes go on.
    drop(occupy(&harness).await);
    let job = submit(&handle, execute()).await;
    assert_eq!(ended(&harness, job).await, ItemState::Succeeded);
    assert!(harness.resources.all_released());
    for item in [item, behind] {
        assert_eq!(harness.item(item).await.state(), &ItemState::Queued);
    }
    let index = handle.index_updates().current();
    let open = index.open_choice.expect("the catalog hears of it");
    assert_eq!(
        (
            open.choice_id,
            open.old_model.as_str(),
            open.new_model.as_str()
        ),
        (choice, "fake-model", "small")
    );
    assert_eq!(index.summary.status, SessionStatus::AwaitingChoice);
    let busy = handle.archive().await.expect_err("it waits");
    assert_eq!(
        busy.kind(),
        ErrorKind::SessionBusy {
            status: SessionStatus::AwaitingChoice
        }
    );
    assert_eq!(harness.provider.calls(), 2, "nothing was sent");

    answer(&handle, choice, SummaryWriter::Old).await;
    assert_eq!(ended(&harness, item).await, ItemState::Succeeded);
    assert_eq!(ended(&harness, behind).await, ItemState::Succeeded);
    assert_eq!(writers(&handle).await, ["fake-model"]);
    let all = events(&handle).await;
    let run = roots(&all)[0].run.as_ref().expect("a run");
    assert_eq!((run.method, run.requests), (SummaryMethod::Whole, 1));
    assert!(
        opening(&harness).contains(SUMMARY),
        "the new model reads on"
    );
    assert_eq!(handle.index_updates().current().open_choice, None);
    assert!(harness.resources.all_released());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_view_tells_what_each_answer_sends() {
    let (harness, handle, _) = switched(vec![text_round(SUMMARY); 16]).await;
    let item = summarise(&handle, None).await;
    let choice = question(&handle).await;
    let view = handle.summary_choice(choice).await.expect("a view");
    assert_eq!(view.record.item_id, item);
    let writers_now = both(view.state);
    let WriterOutlook::Ready { forecast: old, .. } = writers_now.old else {
        panic!("usable: {:?}", writers_now.old);
    };
    assert_eq!((old.method, old.requests), (SummaryMethod::Whole, 1));
    let WriterOutlook::Ready { forecast: new, .. } = writers_now.new else {
        panic!("usable: {:?}", writers_now.new);
    };
    assert_eq!(new.method, SummaryMethod::ToAnchor);

    answer(&handle, choice, SummaryWriter::New).await;
    assert_eq!(ended(&harness, item).await, ItemState::Succeeded);
    assert_eq!(writers(&handle).await, ["small"]);
    let all = events(&handle).await;
    let run = roots(&all)[0].run.as_ref().expect("a run");
    assert_eq!(
        (run.method, run.requests),
        (SummaryMethod::ToAnchor, new.requests)
    );
    let view = handle.summary_choice(choice).await.expect("a view");
    let ChoiceState::Closed(resolution) = view.state else {
        panic!("answered");
    };
    assert_eq!(resolution.end, ChoiceEnd::Answered(SummaryWriter::New));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_answer_wins_and_the_others_learn_whose_it_was() {
    let (harness, handle, _) = switched(vec![text_round(SUMMARY)]).await;
    let item = summarise(&handle, None).await;
    let choice = question(&handle).await;
    let key = idempotency_key();
    let (old, new) = (SummaryWriter::Old, SummaryWriter::New);
    let first = answer_as(&handle, choice, old, device(), key).await;
    assert!(!first.expect("the first").replayed);
    let again = answer_as(&handle, choice, old, device(), key).await;
    assert!(again.expect("the same").replayed);
    let other = answer_as(&handle, choice, new, device(), key).await;
    assert_eq!(
        other.expect_err("another answer").kind(),
        ErrorKind::IdempotencyConflict
    );
    let second = Actor::Device(DeviceId::from_bytes([9; 32]));
    let late = answer_as(&handle, choice, new, second, idempotency_key()).await;
    let late = late.expect_err("too late");
    let ErrorKind::SummaryChoiceClosed { end, by } = late.kind() else {
        panic!("closed, not {late:?}");
    };
    assert_eq!((end, by), (ChoiceEnd::Answered(old), device()));
    let unknown = SummaryChoiceId::from_bytes([9; 16]);
    let missing = ErrorKind::NotFound {
        entity: RuntimeEntity::SummaryChoice,
    };
    let refused = answer_as(&handle, unknown, new, second, idempotency_key()).await;
    assert_eq!(refused.expect_err("unknown").kind(), missing);
    let unread = handle.summary_choice(unknown).await;
    assert_eq!(unread.expect_err("unknown").kind(), missing);
    assert_eq!(ended(&harness, item).await, ItemState::Succeeded);
    assert_eq!(writers(&handle).await, ["fake-model"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn ending_the_command_withdraws_the_question() {
    let (harness, handle, _) = switched(vec![text_round(SUMMARY)]).await;
    let gone = withdrawn(WithdrawnReason::MessageGone);
    let mut last = None;
    for way in 0..3 {
        let item = summarise(&handle, None).await;
        let choice = next_question(&handle, last).await;
        match way {
            0 => drop(stop(&handle, StopScope::Item(item)).await),
            1 => drop(stop(&handle, StopScope::Everything).await),
            _ => {
                let expected = None;
                drop(edit(&handle, EditCommand::Cancel { item, expected }).await);
            }
        }
        assert_eq!(ended(&harness, item).await.kind(), StateKind::Cancelled);
        assert_eq!(end_of(&handle, choice).await, gone);
        assert_eq!(handle.status().current().pending_choice, None);
        let late = answer_as(
            &handle,
            choice,
            SummaryWriter::Old,
            device(),
            idempotency_key(),
        );
        assert!(matches!(
            late.await.expect_err("closed").kind(),
            ErrorKind::SummaryChoiceClosed { end, .. } if Some(end) == gone
        ));
        last = Some(choice);
    }
    assert_eq!(
        (harness.provider.calls(), asked(&handle).await.len()),
        (2, 3)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edited_profile_is_checked_again() {
    let (harness, handle, _) = switched(vec![text_round(SUMMARY)]).await;
    let item = summarise(&handle, None).await;
    let first = question(&handle).await;
    handle.profiles_changed().expect("told");
    settle().await;
    assert_eq!(handle.status().current().pending_choice, Some(first));

    let smaller = FakeProfile::Model("smaller", small_budget());
    harness.models.set(SMALL, smaller);
    handle.profiles_changed().expect("told");
    let second = next_question(&handle, Some(first)).await;
    let changed = withdrawn(WithdrawnReason::ModelChanged);
    assert_eq!(end_of(&handle, first).await, changed);
    let asked = asked(&handle).await;
    assert_eq!(asked[1].question.new.model.as_str(), "smaller");
    assert_eq!((asked.len(), asked[1].item_id), (2, item));

    let large = FakeProfile::Model("smaller", ContextBudget::default());
    harness.models.set(SMALL, large);
    handle.profiles_changed().expect("told");
    assert_eq!(ended(&harness, item).await, ItemState::Succeeded);
    let fits = withdrawn(WithdrawnReason::FitsNow);
    assert_eq!(end_of(&handle, second).await, fits);
    assert_eq!(writers(&handle).await, ["smaller"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_model_that_is_gone_is_shown_and_never_replaced_silently() {
    let (harness, handle, old) = switched(vec![text_round(SUMMARY); 16]).await;
    let other = ContextBudget::default();
    let named = session::re_exports::BoundedText::new("renamed").expect("fits");
    let gone = [
        (FakeProfile::Removed, ModelUnusable::ProfileRemoved),
        (FakeProfile::KeyMissing, ModelUnusable::SecretMissing),
        (
            FakeProfile::Model("renamed", other),
            ModelUnusable::OtherModel { model: named },
        ),
    ];
    let item = summarise(&handle, None).await;
    let mut choice = question(&handle).await;
    for (profile, reason) in gone {
        harness.models.set(old, profile);
        let view = handle.summary_choice(choice).await.expect("a view");
        let writers = both(view.state);
        assert_eq!(writers.old, WriterOutlook::Unusable(reason));
        assert!(matches!(writers.new, WriterOutlook::Ready { .. }));
        // An answer that cannot be honoured leads to a new question.
        answer(&handle, choice, SummaryWriter::Old).await;
        choice = next_question(&handle, Some(choice)).await;
        assert_eq!(harness.item(item).await.state(), &ItemState::Queued);
    }
    assert_eq!(
        (harness.provider.calls(), asked(&handle).await.len()),
        (2, 4)
    );
    answer(&handle, choice, SummaryWriter::New).await;
    assert_eq!(ended(&harness, item).await, ItemState::Succeeded);
    assert_eq!(writers(&handle).await, ["small"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn work_no_person_started_is_refused_instead_of_asked() {
    let (harness, handle, _) = switched(Vec::new()).await;
    let request = EnqueueRequest {
        command: turn_lane(TurnPayload::Summarise { focus: None }),
        by: Actor::Master,
        key: idempotency_key(),
        uploads: Vec::new(),
    };
    let item = handle.enqueue(request).await.expect("queued").item.id();
    let text = "This conversation does not fit small. Switch back to fake-model to summarise it.";
    let refused = (work_queue::FailureClass::Rejected, text.to_owned());
    assert_eq!(failed(&harness, item).await, refused);
    assert!(asked(&handle).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn work_that_goes_first_ends_the_question() {
    let (harness, handle, old) = switched(vec![text_round(SUMMARY)]).await;
    let waiting = summarise(&handle, None).await;
    let choice = question(&handle).await;
    // The user switches back instead of answering.
    let back = SetPolicy::new(
        None,
        ProfileChoice::Set(old),
        TimeoutChoice::Keep,
        Vec::new(),
    );
    let back = turn_lane(TurnPayload::SetPolicy(back.expect("a change")));
    let back = try_submit(&handle, back).await.expect("queued");
    settle().await;
    assert_eq!(harness.item(back).await.state(), &ItemState::Queued);
    let expected = harness.item(back).await.revision();
    let first = EditCommand::Move {
        item: back,
        expected,
        to: MoveTo::Head,
    };
    edit(&handle, first).await;
    assert_eq!(ended(&harness, waiting).await, ItemState::Succeeded);
    let changed = withdrawn(WithdrawnReason::ModelChanged);
    assert_eq!(end_of(&handle, choice).await, changed);
    assert_eq!(writers(&handle).await, ["fake-model"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_command_does_not_ask_the_same_again() {
    let (harness, handle, _) = switched(vec![text_round(SUMMARY)]).await;
    let first = summarise(&handle, None).await;
    let choice = question(&handle).await;
    let second = summarise(&handle, None).await;
    let expected = harness.item(second).await.revision();
    let to = MoveTo::Head;
    let item = second;
    edit(&handle, EditCommand::Move { item, expected, to }).await;
    settle().await;
    assert_eq!(asked(&handle).await.len(), 1);
    answer(&handle, choice, SummaryWriter::Old).await;
    assert_eq!(ended(&harness, second).await, ItemState::Succeeded);
    let state = ended(&harness, first).await;
    assert_eq!(state.kind(), StateKind::Failed, "nothing is left to do");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_holds_after_a_stop_and_ends_with_a_failure() {
    let hang = vec![super::fixtures::start(), Step::Hang];
    let fails = vec![Step::Fail(agent::ErrorKind::Billing, "no credit")];
    let (harness, handle, _) = switched(vec![hang, fails]).await;
    let stopped = summarise(&handle, None).await;
    let choice = question(&handle).await;
    answer(&handle, choice, SummaryWriter::Old).await;
    wait_calls(&harness.provider, 3).await;
    stop_running(&handle).await;
    assert_eq!(ended(&harness, stopped).await.kind(), StateKind::Stopped);

    let item = summarise(&handle, None).await;
    assert_eq!(ended(&harness, item).await.kind(), StateKind::Failed);
    let all = events(&handle).await;
    let ends: Vec<_> = failures(&all).iter().map(|end| end.failure).collect();
    assert_eq!(ends[0], SummaryFailure::Stopped);
    assert_eq!((ends.len(), asked(&handle).await.len()), (2, 1));

    summarise(&handle, None).await;
    next_question(&handle, Some(choice)).await;
    assert_eq!(starts(&all), 2);
}

/// The items of the turn lane that summarise.
async fn commands(handle: &SessionHandle) -> Vec<ItemId> {
    let items = handle.list_queue(64).await.expect("list").items;
    let commands = items.iter().filter(|item| {
        matches!(
            item.payload(),
            ItemPayload::Turn(TurnPayload::Summarise { .. })
        )
    });
    commands.map(work_queue::WorkItem::id).collect()
}

/// What both answers of an open question mean.
#[track_caller]
fn both(state: ChoiceState<WriterOutlooks>) -> WriterOutlooks {
    match state {
        ChoiceState::Open(writers) => writers,
        ChoiceState::Closed(end) => panic!("closed: {end:?}"),
    }
}
