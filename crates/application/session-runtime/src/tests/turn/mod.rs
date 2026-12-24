//! Streamed turns end to end, content placement, and pre-effect failures.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::Arc;

use session::{
    SessionEvent, SessionStatus, TurnEnd,
    re_exports::{Content, FailureClass},
};
use work_queue::{ItemState, StateKind};

use crate::{DeltaMode, Subscription, SubscriptionItem};

use super::fixtures::Step;
use super::fixtures::{
    Harness, config, decode, delta, enqueue, events, exit_of, finished, next, start, subscribe,
    text_round, wait_events,
};

/// Waits for `expected` as streamed text or as the completed block: a subscriber that
/// catches up past `BlockCompleted` correctly drops that block's deltas.
async fn wait_block_text(subscription: &mut Subscription, expected: &str) {
    let mut text = String::new();
    loop {
        let item = next(subscription).await;
        let completed = decode(&item).iter().any(|event| {
            matches!(event, SessionEvent::BlockCompleted(block)
                if matches!(&block.content, Content::Inline(inline) if inline.as_str() == expected))
        });
        if let SubscriptionItem::BlockDelta { text: part, .. } = item {
            text.push_str(&part);
        }
        if completed || text == expected {
            return;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn streamed_turn_commits_its_block_and_succeeds_against_sqlite() {
    let script = vec![
        start(),
        delta("hello "),
        delta("streamed "),
        delta("world"),
        Step::Event(agent::ModelEvent::Finish {
            reason: agent::FinishReason::EndTurn,
        }),
    ];
    let mut harness = Harness::new(vec![script], config(|_| {})).await;
    let (handle, exit) = harness.start().await;
    let mut live = subscribe(&handle, 0, None, DeltaMode::On).await;
    let item = enqueue(&handle, "say hello").await;
    wait_block_text(&mut live, "hello streamed world").await;
    let row = harness.wait_item(item, |state| state.is_terminal()).await;
    assert_eq!(row.state(), &ItemState::Succeeded);
    let events = events(&handle).await;
    let kinds: Vec<_> = events.iter().map(SessionEvent::kind).collect();
    let completed = events.iter().find_map(|event| match event {
        SessionEvent::BlockCompleted(block) => Some(block.content.clone()),
        _ => None,
    });
    assert!(
        matches!(completed, Some(Content::Inline(text)) if text.as_str() == "hello streamed world")
    );
    assert!(matches!(finished(&events)[..], [finished] if finished.end == TurnEnd::Completed));
    assert!(
        kinds.len() >= 8,
        "claim, round, block and completion events"
    );
    assert_eq!(handle.status().current().status, SessionStatus::Idle);
    assert!(harness.resources.all_released());
    timeout_shutdown(&handle).await;
    assert_eq!(exit_of(exit).await, Ok(()));
}

#[tokio::test(flavor = "multi_thread")]
async fn reply_longer_than_the_inline_limit_is_stored_as_a_blob() {
    let body = "x".repeat(30 * 1024);
    let mut harness = Harness::new(vec![text_round(&body)], config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "long").await;
    harness.wait_item(item, ItemState::is_terminal).await;
    let events = events(&handle).await;
    let content = events.iter().find_map(|event| match event {
        SessionEvent::BlockCompleted(block) => Some(block.content.clone()),
        _ => None,
    });
    let Some(Content::Blob { blob, preview }) = content else {
        panic!("expected a blob, got {content:?}");
    };
    assert_eq!(blob.size, 30 * 1024);
    assert!(preview.as_str().len() <= 2048);
    let reader = harness.reader().await;
    assert!(reader.blob_authorised(blob.digest).await.expect("read"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_provider_failure_records_its_detail_apart_from_the_message() {
    let round = vec![Step::Fail(
        agent::ErrorKind::ModelUnavailable,
        "0 endpoints\u{7} available",
    )];
    let mut harness = Harness::new(vec![round], config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "hello").await;
    harness.wait_item(item, ItemState::is_terminal).await;
    let events = wait_events(&handle, |events| !finished(events).is_empty()).await;
    let Some(TurnEnd::Failed {
        class,
        message,
        detail,
        ..
    }) = finished(&events).first().map(|end| end.end.clone())
    else {
        panic!("expected a failed turn");
    };
    assert_eq!(class, FailureClass::ProviderModelUnavailable);
    assert_eq!(
        message.as_ref().map(|m| m.as_str()),
        Some("provider failed")
    );
    assert_eq!(
        detail.as_ref().map(|d| d.as_str()),
        Some("0 endpoints available")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn turn_without_a_profile_fails_no_profile_at_claim() {
    let mut harness = Harness::new(vec![text_round("unused")], config(|_| {})).await;
    harness
        .models
        .no_profile
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "hello").await;
    let row = harness.wait_item(item, ItemState::is_terminal).await;
    assert_eq!(row.state().kind(), StateKind::Failed);
    let events = wait_events(&handle, |events| !finished(events).is_empty()).await;
    assert!(matches!(
        finished(&events).first().map(|end| &end.end),
        Some(TurnEnd::Failed {
            class: FailureClass::NoProfile,
            ..
        })
    ));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, SessionEvent::UserMessage(_)))
    );
    assert_eq!(harness.provider.calls(), 0);
    assert!(harness.resources.all_released());
}

pub(super) async fn timeout_shutdown(handle: &crate::SessionHandle) {
    tokio::time::timeout(super::fixtures::WAIT, handle.shutdown())
        .await
        .expect("shutdown in time")
        .expect("shutdown accepted");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cut_reply_is_durable_and_the_next_message_continues_with_a_note() {
    use session::re_exports::{OutputLimit, ReplyCut};
    let cut_round = vec![
        start(),
        delta("half an"),
        Step::Event(agent::ModelEvent::Usage(agent::TokenUsage {
            input: 10,
            output: 8_192,
            reasoning: 8_000,
            ..agent::TokenUsage::default()
        })),
        Step::Event(agent::ModelEvent::Finish {
            reason: agent::FinishReason::MaxTokens,
        }),
    ];
    let mut harness = Harness::new(vec![cut_round, text_round("whole")], config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "hello").await;
    let row = harness.wait_item(item, ItemState::is_terminal).await;
    assert!(
        matches!(
            row.state(),
            ItemState::Failed {
                class: FailureClass::OutputLimit,
                ..
            }
        ),
        "{:?}",
        row.state()
    );
    let after_cut = wait_events(&handle, |events| finished(events).len() == 1).await;
    assert_eq!(
        finished(&after_cut)[0].end,
        TurnEnd::CutOff {
            cut: ReplyCut::OutputLimit {
                output_tokens: 8_192,
                reasoning_tokens: 8_000,
                limit: OutputLimit::Provider,
            }
        }
    );
    let next_item = enqueue(&handle, "go on").await;
    let row = harness.wait_item(next_item, ItemState::is_terminal).await;
    assert_eq!(row.state(), &ItemState::Succeeded);
    let requests = harness.provider.requests.lock().expect("lock").clone();
    let users: Vec<&str> = requests[1]
        .messages()
        .iter()
        .filter_map(|message| match message {
            agent::ChatMessage::User { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(users.len(), 2, "{users:?}");
    assert_eq!(
        users[1],
        "[Note from the system: your previous reply was cut off, because it reached its output \
         limit.]\n\ngo on"
    );
    assert_eq!(handle.status().current().status, SessionStatus::Idle);
}
