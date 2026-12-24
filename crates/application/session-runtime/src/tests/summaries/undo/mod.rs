//! Undo and redo of a summary: what the next request reads, and when it is refused.
use crate::prelude::*;

use session::re_exports::ContextRootId;
use work_queue::SelectContextRoot;

use super::{
    super::{
        fixtures::{device, idempotency_key},
        plans::{accept, planned},
    },
    *,
};
use crate::{ErrorKind, RuntimeEntity};

fn select(turn: TurnId, root: Option<ContextRootId>) -> work_queue::EnqueueCommand {
    turn_lane(TurnPayload::SelectContextRoot(SelectContextRoot {
        turn,
        root,
    }))
}

async fn selected(
    harness: &Harness,
    handle: &SessionHandle,
    turn: TurnId,
    root: Option<ContextRootId>,
) {
    let item = try_submit(handle, select(turn, root))
        .await
        .expect("queued");
    assert_eq!(ended(harness, item).await, ItemState::Succeeded);
}

async fn refused(
    harness: &Harness,
    handle: &SessionHandle,
    turn: TurnId,
    root: Option<ContextRootId>,
) -> String {
    let item = try_submit(handle, select(turn, root))
        .await
        .expect("queued");
    let (class, message) = failed(harness, item).await;
    assert_eq!(class, FailureClass::Rejected);
    message
}

/// Summarises after the last turn and returns the root.
async fn summarised(harness: &Harness, handle: &SessionHandle) -> ContextRootId {
    let item = summarise(handle, None).await;
    assert_eq!(ended(harness, item).await, ItemState::Succeeded);
    roots(&events(handle).await)
        .last()
        .expect("a root")
        .root
        .head
        .id
}

#[tokio::test(flavor = "multi_thread")]
async fn undo_brings_the_conversation_back_and_redo_the_summary() {
    let after = vec![text_round(SUMMARY), text_round("ok")];
    let (mut harness, handle, [_, leaf]) = talked(after).await;
    let root = summarised(&harness, &handle).await;
    selected(&harness, &handle, leaf, None).await;
    assert_eq!(
        refused(&harness, &handle, leaf, None).await,
        "the model already reads the conversation this way"
    );
    // The choice survives a restart.
    harness.crash().await;
    let (handle, _exit) = harness.start().await;
    let third = run(&harness, &handle, "go on").await;
    let opening_of = opening(&harness);
    assert!(opening_of.ends_with("tidy up") && !opening_of.contains(SUMMARY));

    // The summary belongs to a turn that is not the last one any more.
    let gone = "that summary is not part of this conversation";
    assert_eq!(refused(&harness, &handle, third, Some(root)).await, gone);
    assert_eq!(
        refused(&harness, &handle, leaf, Some(root)).await,
        "the conversation went on since"
    );
    let back = turn_lane(TurnPayload::SetActiveBranch { leaf });
    let back = try_submit(&handle, back).await.expect("queued");
    ended(&harness, back).await;
    selected(&harness, &handle, leaf, Some(root)).await;
    run(&harness, &handle, "another way").await;
    assert!(opening(&harness).contains(SUMMARY));

    // The other branch keeps its own choice.
    let there = turn_lane(TurnPayload::SetActiveBranch { leaf: third });
    ended(&harness, try_submit(&handle, there).await.expect("queued")).await;
    run(&harness, &handle, "here").await;
    assert!(!opening(&harness).contains(SUMMARY));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_undo_after_later_turns_goes_back_through_the_older_summaries() {
    let after = vec![
        text_round(SUMMARY),
        long_round("third"),
        long_round("fourth"),
        text_round(&SUMMARY.replace("Tidy.", "Tidy more.")),
        text_round("ok"),
    ];
    let (harness, handle, _) = talked(after).await;
    let first = summarised(&harness, &handle).await;
    run(&harness, &handle, "c").await;
    let leaf = run(&harness, &handle, "d").await;
    let second = summarised(&harness, &handle).await;
    assert_ne!(first, second);
    selected(&harness, &handle, leaf, Some(first)).await;
    run(&harness, &handle, "e").await;
    assert!(opening(&harness).contains(SUMMARY));

    // Regenerating the turn starts from what it started from.
    let turn = events(&handle)
        .await
        .iter()
        .rev()
        .find_map(|event| match event {
            SessionEvent::TurnStarted(started) => Some(started.turn_id),
            _ => None,
        });
    let turn = turn.expect("a turn");
    selected(&harness, &handle, turn, None).await;
    // The summary it began with can be brought back, and undone again.
    selected(&harness, &handle, turn, Some(first)).await;
    selected(&harness, &handle, turn, None).await;
    let again = turn_lane(TurnPayload::Regenerate { turn });
    let again = try_submit(&handle, again).await.expect("queued");
    ended(&harness, again).await;
    assert!(opening(&harness).contains(SUMMARY));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fresh_start_can_be_undone_too() {
    let (harness, handle, leaf, plan) = planned(vec![text_round("done")]).await;
    let item = accept(&handle, plan, leaf, PlanStart::Fresh).await;
    ended(&harness, item).await;
    let turn = turn_of(&events(&handle).await, item).turn_id;
    selected(&harness, &handle, turn, None).await;
    run(&harness, &handle, "why?").await;
    assert!(opening(&harness).contains("plan the retry"));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_summary_or_turn_is_not_queued() {
    let (_harness, handle, [_, leaf]) = talked(Vec::new()).await;
    let entity = |entity| ErrorKind::NotFound { entity };
    let root = try_submit(
        &handle,
        select(leaf, Some(ContextRootId::from_bytes([9; 16]))),
    )
    .await;
    let root = root.expect_err("no such root");
    assert_eq!(root.kind(), entity(RuntimeEntity::ContextRoot));
    let turn = try_submit(&handle, select(TurnId::from_bytes([9; 16]), None)).await;
    let turn = turn.expect_err("no such turn");
    assert_eq!(turn.kind(), entity(RuntimeEntity::Turn));
}
