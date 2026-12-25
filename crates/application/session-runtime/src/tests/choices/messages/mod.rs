//! The question for a message: another model is to answer a conversation it cannot hold.
use crate::prelude::*;

use session::RootPlace;
use work_queue::{FailureClass, TurnOverrides};

use super::{
    super::{
        branches::turn_of,
        fixtures::{Fault, Rule, Target, sent, start, turn_command},
        plans::crash::reached,
        retry::try_retry,
        summaries::run,
    },
    *,
};

/// Lets the answer to `item` come from `profile`.
async fn use_model(harness: &Harness, handle: &SessionHandle, item: ItemId, profile: ProfileId) {
    let command = EditCommand::SetOptions {
        item,
        expected: harness.item(item).await.revision(),
        delivery: None,
        overrides: Some(TurnOverrides {
            profile: Some(profile),
            mode: None,
        }),
    };
    edit(handle, command).await;
}

/// The model that ran the turn of `item`.
async fn answered_by(handle: &SessionHandle, item: ItemId) -> String {
    turn_of(&events(handle).await, item)
        .model
        .as_str()
        .to_owned()
}

fn last_request(harness: &Harness) -> String {
    let requests = harness.provider.requests.lock().expect("lock");
    sent(requests.last().expect("a request"))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_waits_unsent_and_holds_nothing_until_a_person_answers() {
    for (writer, wrote) in [
        (SummaryWriter::Old, "fake-model"),
        (SummaryWriter::New, "small"),
    ] {
        let after = vec![text_round(SUMMARY), text_round("done"), text_round("more")];
        let (harness, handle, old) = switched(after).await;
        let item = enqueue(&handle, "and now?").await;
        let choice = question(&handle).await;
        let asked = asked(&handle).await;
        assert_eq!((asked.len(), asked[0].item_id), (1, item));
        assert_eq!(asked[0].question.old.profile_id, old);
        assert_eq!(asked[0].size.limit_tokens, SMALL_INPUT);
        assert_eq!(harness.item(item).await.state(), &ItemState::Queued);
        drop(occupy(&harness).await);
        assert!(harness.resources.all_released());
        assert_eq!(harness.provider.calls(), 2, "nothing was sent");
        let view = handle.summary_choice(choice).await.expect("a view");
        let writers_now = both(view.state);
        for outlook in [writers_now.old, writers_now.new] {
            assert!(
                matches!(outlook, WriterOutlook::Ready { .. }),
                "{outlook:?}"
            );
        }

        answer(&handle, choice, writer).await;
        assert_eq!(ended(&harness, item).await, ItemState::Succeeded);
        assert_eq!(writers(&handle).await, [wrote]);
        assert_eq!(answered_by(&handle, item).await, "small");
        let all = events(&handle).await;
        let turn = turn_of(&all, item).turn_id;
        assert!(matches!(roots(&all)[0].root.head.place,
            RootPlace::BeforeRound { turn: at, round } if at == turn && round.get() == 1));
        let requests = harness.provider.requests.lock().expect("lock").clone();
        assert!(!sent(&requests[2]).contains("and now?"));
        assert!(opening(&harness).contains(SUMMARY));
        assert!(last_request(&harness).contains("and now?"));
        assert!(harness.resources.all_released());
        // The summary stays, so the next message is not asked about.
        run(&harness, &handle, "and then?").await;
        assert_eq!(super::asked(&handle).await.len(), 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_old_model_can_answer_this_message_instead() {
    let (harness, handle, old) = switched(vec![text_round("done")]).await;
    let item = enqueue(&handle, "and now?").await;
    let choice = question(&handle).await;
    use_model(&harness, &handle, item, old).await;
    assert_eq!(ended(&harness, item).await, ItemState::Succeeded);
    let changed = withdrawn(WithdrawnReason::ModelChanged);
    assert_eq!(end_of(&handle, choice).await, changed);
    assert_eq!(answered_by(&handle, item).await, "fake-model");
    assert_eq!(starts(&events(&handle).await), 0);
    // Only this message: the next one asks again.
    enqueue(&handle, "and then?").await;
    next_question(&handle, Some(choice)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_no_person_sent_is_refused_instead_of_asked() {
    let (harness, handle, _) = switched(Vec::new()).await;
    let request = EnqueueRequest {
        command: turn_command("wake up"),
        by: Actor::Master,
        key: idempotency_key(),
        uploads: Vec::new(),
    };
    let item = handle.enqueue(request).await.expect("queued").item.id();
    let text = "This conversation does not fit small. Switch back to fake-model to go on.";
    let refused = (FailureClass::Rejected, text.to_owned());
    assert_eq!(failed(&harness, item).await, refused);
    assert!(asked(&handle).await.is_empty());
    assert_eq!(harness.provider.calls(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_conversation_that_fits_the_new_model_is_not_asked_about() {
    let after = vec![text_round("done")];
    let (harness, handle, _) = switched(after).await;
    let large = FakeProfile::Model("other", ContextBudget::default());
    harness.models.set(SMALL, large);
    run(&harness, &handle, "and now?").await;
    // The same model with a smaller window summarises without a question.
    harness
        .models
        .set(SMALL, FakeProfile::Model("other", small_budget()));
    harness.provider.push(text_round(SUMMARY));
    run(&harness, &handle, "and then?").await;
    assert!(asked(&handle).await.is_empty());
    assert_eq!(writers(&handle).await, ["other"]);
}

/// The new model claims to hold everything, but its server refuses it.
async fn refused_once(harness: &Harness, handle: &SessionHandle) -> ItemId {
    let claimed = FakeProfile::Model("small", ContextBudget::default());
    harness.models.set(SMALL, claimed);
    let too_large = Step::Fail(agent::ErrorKind::ContextTooLarge, "too long");
    harness.provider.push(vec![too_large]);
    let item = enqueue(handle, "and now?").await;
    let text = "This conversation does not fit small. Retry to choose who summarises it.";
    let refused = (FailureClass::ContextTooLarge, text.to_owned());
    assert_eq!(failed(harness, item).await, refused);
    assert!(asked(handle).await.is_empty());
    item
}

#[tokio::test(flavor = "multi_thread")]
async fn after_a_refusal_a_retry_asks() {
    let (harness, handle, _) = switched(Vec::new()).await;
    let item = refused_once(&harness, &handle).await;
    let again = try_retry(&handle, item).await.expect("retried").item.id();
    let choice = question(&handle).await;
    let evidence = asked(&handle).await[0].size.evidence;
    assert_eq!(evidence, ChoiceEvidence::Refused);
    let view = handle.summary_choice(choice).await.expect("a view");
    let WriterOutlook::Ready { forecast, .. } = both(view.state).new else {
        panic!("usable");
    };
    assert_ne!(
        forecast.method,
        SummaryMethod::Whole,
        "it was refused whole"
    );
    harness.provider.push(text_round(SUMMARY));
    harness.provider.push(text_round("done"));
    answer(&handle, choice, SummaryWriter::New).await;
    assert_eq!(ended(&harness, again).await, ItemState::Succeeded);
    let all = events(&handle).await;
    let run = roots(&all)[0].run.as_ref().expect("a run");
    assert_eq!(run.method, forecast.method);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_keeps_the_answer_and_a_failure_ends_it() {
    let hang = vec![start(), Step::Hang];
    let fails = vec![Step::Fail(agent::ErrorKind::Billing, "no credit")];
    let (harness, handle, _) = switched(vec![hang, fails]).await;
    let stopped = enqueue(&handle, "and now?").await;
    let choice = question(&handle).await;
    answer(&handle, choice, SummaryWriter::Old).await;
    wait_calls(&harness.provider, 3).await;
    stop_running(&handle).await;
    assert_eq!(ended(&harness, stopped).await.kind(), StateKind::Stopped);

    let item = try_retry(&handle, stopped)
        .await
        .expect("retried")
        .item
        .id();
    let (class, message) = failed(&harness, item).await;
    assert_eq!(class, FailureClass::SummaryFailed);
    assert_eq!(
        message,
        "The conversation is full and could not be summarised."
    );
    assert_eq!(asked(&handle).await.len(), 1);
    try_retry(&handle, item).await.expect("retried");
    next_question(&handle, Some(choice)).await;
}

/// Crashes at commit `nth` counted from the message; returns whether it was reached.
async fn crash_at(nth: usize, fault: Fault, writer: SummaryWriter) -> bool {
    let (mut harness, handle, _) = switched(vec![text_round(SUMMARY); 16]).await;
    let rule = Rule::new(Target::Nth(nth), fault.clone());
    harness.store.arm(std::sync::Arc::clone(&rule));
    let work = async {
        let item = enqueue(&handle, "and now?").await;
        let choice = question(&handle).await;
        answer(&handle, choice, writer).await;
        harness.wait_item(item, ItemState::is_terminal).await;
    };
    let hit = reached(&rule, work).await;
    harness.crash().await;
    harness.store.arm(Rule::new(Target::Nth(usize::MAX), fault));
    let (handle, _exit) = harness.start().await;
    let mut open = None;
    let finish = async |open: &mut Option<SummaryChoiceId>| loop {
        let status = handle.status().current();
        if status.pending_choice.is_some() && status.pending_choice != *open {
            *open = status.pending_choice;
            answer(&handle, open.expect("open"), writer).await;
        }
        let items = handle.list_queue(64).await.expect("list").items;
        if items.iter().all(|item| item.state().is_terminal()) {
            break;
        }
        sleep(Duration::from_millis(5)).await;
    };
    finish(&mut open).await;
    // The next message needs no second answer, wherever the crash was.
    enqueue(&handle, "go on").await;
    finish(&mut open).await;
    assert_eq!(asked(&handle).await.len(), 1, "commit {nth}");
    let chosen = match writer {
        SummaryWriter::Old => "fake-model",
        SummaryWriter::New => "small",
    };
    let writers = writers(&handle).await;
    assert!(writers.iter().all(|writer| writer == chosen), "{writers:?}");
    hit
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_at_every_commit_keeps_the_question_or_its_answer() {
    for writer in [SummaryWriter::Old, SummaryWriter::New] {
        for fault in [Fault::HangBefore, Fault::HangAfter] {
            for nth in 0.. {
                if !Box::pin(crash_at(nth, fault.clone(), writer)).await {
                    break;
                }
            }
        }
    }
}
