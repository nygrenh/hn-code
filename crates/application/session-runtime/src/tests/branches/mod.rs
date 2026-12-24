//! Branches through the actor: regenerate, edit-and-resend, the shared active leaf, and
//! turn-lane changes that no longer apply at claim.
use crate::prelude::*;

use session::{
    SessionEvent, TurnLineage,
    re_exports::{BranchCause, Content, ItemId, RuleId, TurnId},
};
use tokio::time::timeout;
use work_queue::{
    Delivery, EnqueueCommand, FailureClass, ItemPayload, ItemState, Lane, MessageContent,
    PolicyRuleChange, ProfileChoice, SetPolicy, TimeoutChoice, TurnMessage, TurnOverrides,
    TurnPayload,
};

use super::fixtures::{
    Harness, WAIT, config, device, enqueue, events, idempotency_key, text_round,
};
use crate::{EnqueueRequest, ErrorKind, SessionHandle};

pub(super) fn turn_lane(payload: TurnPayload) -> EnqueueCommand {
    EnqueueCommand::new(
        Lane::Turn,
        ItemPayload::Turn(payload),
        TurnOverrides::default(),
        Delivery::NextTurn,
    )
    .expect("turn-lane command")
}

pub(super) async fn try_submit(
    handle: &SessionHandle,
    command: EnqueueCommand,
) -> Result<ItemId, Error> {
    timeout(
        WAIT,
        handle.enqueue(EnqueueRequest {
            command,
            by: device(),
            key: idempotency_key(),
            uploads: Vec::new(),
        }),
    )
    .await
    .expect("enqueue in time")
    .map(|enqueued| enqueued.item.id())
}

pub(super) fn turn_of(events: &[SessionEvent], item: ItemId) -> session::TurnStarted {
    events
        .iter()
        .find_map(|event| match event {
            SessionEvent::TurnStarted(started) if started.item_id == item => {
                Some((**started).clone())
            }
            _ => None,
        })
        .expect("started")
}

fn user_text(events: &[SessionEvent], turn: TurnId) -> String {
    events
        .iter()
        .find_map(|event| match event {
            SessionEvent::UserMessage(message) if message.turn_id == turn => {
                match &message.content {
                    Content::Inline(text) => Some(text.as_str().to_owned()),
                    Content::Blob { preview, .. } => Some(preview.as_str().to_owned()),
                }
            }
            _ => None,
        })
        .expect("user message")
}

/// Two finished turns, `a` then `b` as its child.
async fn two_turns(harness: &mut Harness) -> (SessionHandle, TurnId, TurnId) {
    let (handle, _exit) = harness.start().await;
    let a = enqueue(&handle, "a").await;
    harness.wait_item(a, ItemState::is_terminal).await;
    let b = enqueue(&handle, "b").await;
    harness.wait_item(b, ItemState::is_terminal).await;
    let events = events(&handle).await;
    (
        handle,
        turn_of(&events, a).turn_id,
        turn_of(&events, b).turn_id,
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn regenerate_branches_from_the_parent_and_moves_the_shared_leaf() {
    let mut harness = Harness::new(vec![text_round("reply")], config(|_| {})).await;
    let (handle, a, b) = two_turns(&mut harness).await;
    let item = try_submit(&handle, turn_lane(TurnPayload::Regenerate { turn: b }))
        .await
        .expect("regenerate");
    harness.wait_item(item, ItemState::is_terminal).await;
    let events = events(&handle).await;
    let c = turn_of(&events, item);
    assert_eq!(c.parent_turn_id, Some(a));
    assert_eq!(c.lineage, TurnLineage::Regenerate { supersedes: b });
    assert_eq!(user_text(&events, c.turn_id), "b", "same user content");
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::ActiveBranchSet(set)
            if set.leaf_turn_id == c.turn_id && set.cause == BranchCause::BranchStarted
    )));
    assert_eq!(
        handle.index_updates().current().summary.active_leaf,
        Some(c.turn_id)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn edit_and_resend_sends_the_new_content_as_a_sibling() {
    let mut harness = Harness::new(vec![text_round("reply")], config(|_| {})).await;
    let (handle, a, _b) = two_turns(&mut harness).await;
    let message = TurnMessage::new(
        MessageContent::inline("a, edited").expect("inline"),
        Vec::new(),
    )
    .expect("message");
    let item = try_submit(
        &handle,
        turn_lane(TurnPayload::EditAndResend { turn: a, message }),
    )
    .await
    .expect("edit and resend");
    harness.wait_item(item, ItemState::is_terminal).await;
    let events = events(&handle).await;
    let edited = turn_of(&events, item);
    assert_eq!(edited.parent_turn_id, None, "a sibling of the root");
    assert_eq!(edited.lineage, TurnLineage::Edit { supersedes: a });
    assert_eq!(user_text(&events, edited.turn_id), "a, edited");
}

#[tokio::test(flavor = "multi_thread")]
async fn set_active_branch_is_ordered_with_the_turn_sent_after_it() {
    let mut harness = Harness::new(vec![text_round("reply")], config(|_| {})).await;
    let (handle, a, b) = two_turns(&mut harness).await;
    let regenerated = try_submit(&handle, turn_lane(TurnPayload::Regenerate { turn: b }))
        .await
        .expect("regenerate");
    let switch = try_submit(&handle, turn_lane(TurnPayload::SetActiveBranch { leaf: b }))
        .await
        .expect("switch");
    let next = enqueue(&handle, "continue b").await;
    harness.wait_item(next, ItemState::is_terminal).await;
    assert_eq!(harness.item(switch).await.state(), &ItemState::Succeeded);
    let events = events(&handle).await;
    let regenerated = turn_of(&events, regenerated);
    assert_eq!(regenerated.parent_turn_id, Some(a));
    assert_eq!(turn_of(&events, next).parent_turn_id, Some(b));
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::ActiveBranchSet(set)
            if set.leaf_turn_id == b && set.cause == BranchCause::Explicit
    )));
}

#[tokio::test(flavor = "multi_thread")]
async fn branch_commands_naming_an_unknown_turn_are_not_found() {
    let mut harness = Harness::new(vec![text_round("reply")], config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let unknown = TurnId::from_bytes([9; 16]);
    for payload in [
        TurnPayload::SetActiveBranch { leaf: unknown },
        TurnPayload::Regenerate { turn: unknown },
    ] {
        let error = try_submit(&handle, turn_lane(payload))
            .await
            .expect_err("unknown turn");
        assert!(matches!(
            error.kind(),
            ErrorKind::NotFound {
                entity: crate::RuntimeEntity::Turn
            }
        ));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn set_policy_that_no_longer_applies_fails_rejected_and_the_lane_moves_on() {
    let mut harness = Harness::new(vec![text_round("reply")], config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let change = SetPolicy::new(
        None,
        ProfileChoice::Keep,
        TimeoutChoice::Keep,
        vec![PolicyRuleChange::Remove(RuleId::from_bytes([9; 16]))],
    )
    .expect("policy");
    let stale = try_submit(&handle, turn_lane(TurnPayload::SetPolicy(change)))
        .await
        .expect("accepted");
    let next = enqueue(&handle, "after").await;
    let row = harness.wait_item(stale, ItemState::is_terminal).await;
    assert!(matches!(
        row.state(),
        ItemState::Failed {
            class: FailureClass::Rejected,
            ..
        }
    ));
    assert_eq!(
        harness
            .wait_item(next, ItemState::is_terminal)
            .await
            .state(),
        &ItemState::Succeeded
    );
}
