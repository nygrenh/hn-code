//! What earlier scripts of a branch saw of a file decides whether a later one may replace it.
use crate::prelude::*;

use session::re_exports::{ItemId, TurnId};
use work_queue::PlanStart;

use super::{
    super::{
        branches::turn_of,
        fixtures::{Fault, Rule, Target, enqueue_command, events as session_events},
        plans::{accept, planning_command, proposed},
        summaries::SUMMARY,
    },
    *,
};

const CHANGED: &str = "'a.txt' changed after it was last read in this conversation.";
const UNKNOWN: &str = "which version of it this conversation saw is not known.";

/// A session with `a.txt` in its project, whose writes need no approval.
async fn session() -> (Harness, SessionHandle) {
    let mut harness = harness(Vec::new(), |_| {}).await;
    harness.provider.clear();
    put(&harness, "one\n");
    let (handle, _exit) = harness.start().await;
    set(&harness, &handle, None, &[all_writes()]).await;
    (harness, handle)
}

/// Changes `a.txt` as the user would, outside of any script.
fn put(harness: &Harness, text: &str) {
    fs::write(harness.folder().join("a.txt"), text).expect("file");
}

fn text(harness: &Harness) -> String {
    fs::read_to_string(harness.folder().join("a.txt")).expect("text")
}

fn read(text: &str) -> Value {
    json!({ "files": [["read", "a.txt", text]] })
}

fn overwrite() -> Value {
    json!({ "calls": [write("a.txt", "mine\n")] })
}

async fn ended(harness: &Harness, handle: &SessionHandle, item: ItemId) -> TurnId {
    let row = harness.wait_item(item, ItemState::is_terminal).await;
    assert_eq!(row.state(), &ItemState::Succeeded);
    turn_of(&session_events(handle).await, item).turn_id
}

fn next_round(harness: &Harness, script: Value) {
    // A refused write ends its turn early, so its last round may be left over.
    harness.provider.clear();
    harness.provider.push(script_round("c", script));
    harness.provider.push(text_round("done"));
}

async fn run(harness: &Harness, handle: &SessionHandle, script: Value) -> TurnId {
    next_round(harness, script);
    let item = enqueue(handle, "go").await;
    ended(harness, handle, item).await
}

/// Makes `leaf` the end of the active branch.
async fn go_back(harness: &Harness, handle: &SessionHandle, leaf: TurnId) {
    let back = turn_lane(TurnPayload::SetActiveBranch { leaf });
    let item = try_submit(handle, back).await.expect("queued");
    harness.wait_item(item, ItemState::is_terminal).await;
}

/// Asserts that the write of `item` was refused for `reason` and left the user's text alone.
/// The fake script does not catch the refusal, so its turn fails with it.
async fn refused(harness: &Harness, item: ItemId, reason: &str) {
    let row = harness.wait_item(item, ItemState::is_terminal).await;
    let ItemState::Failed { message, .. } = row.state() else {
        panic!("the write was not refused: {:?}", row.state());
    };
    let message = message.as_ref().expect("a message").as_str();
    assert!(
        message.contains(reason) && message.contains("Read the whole file again"),
        "{message}"
    );
    assert_eq!(text(harness), "theirs\n");
}

async fn assert_refused(harness: &Harness, handle: &SessionHandle, reason: &str) {
    next_round(harness, overwrite());
    let item = enqueue(handle, "go").await;
    refused(harness, item, reason).await;
}

async fn assert_written(harness: &Harness, handle: &SessionHandle) {
    run(harness, handle, overwrite()).await;
    assert_eq!(text(harness), "mine\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_read_by_one_script_and_changed_by_the_user_is_not_replaced_by_the_next() {
    let (mut harness, handle) = session().await;
    run(&harness, &handle, read("one\n")).await;
    put(&harness, "theirs\n");
    assert_refused(&harness, &handle, CHANGED).await;
    harness.crash().await;
    let (handle, _exit) = harness.start().await;
    assert_refused(&harness, &handle, CHANGED).await;
    run(&harness, &handle, read("theirs\n")).await;
    assert_written(&harness, &handle).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_script_that_failed_still_saw_what_it_read() {
    let (harness, handle) = session().await;
    let failing = json!({ "files": [["read", "a.txt", "one\n"]], "fail": true });
    run(&harness, &handle, failing).await;
    put(&harness, "theirs\n");
    assert_refused(&harness, &handle, CHANGED).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn each_branch_knows_only_what_it_saw_itself() {
    let (harness, handle) = session().await;
    run(&harness, &handle, json!({})).await;
    let second = run(&harness, &handle, read("one\n")).await;
    put(&harness, "theirs\n");
    // Regenerated, the turn is a sibling of the one that read the file.
    next_round(&harness, overwrite());
    let again = turn_lane(TurnPayload::Regenerate { turn: second });
    let item = try_submit(&handle, again).await.expect("queued");
    ended(&harness, &handle, item).await;
    assert_eq!(text(&harness), "mine\n");
    // Back on the branch that read it, the other branch's write is somebody's change.
    put(&harness, "theirs\n");
    go_back(&harness, &handle, second).await;
    assert_refused(&harness, &handle, CHANGED).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_undone_write_is_a_change_the_conversation_has_not_seen() {
    let (harness, handle) = session().await;
    let first = run(&harness, &handle, read("one\n")).await;
    let theirs = json!({ "calls": [write("a.txt", "theirs\n")] });
    run(&harness, &handle, theirs).await;
    assert_eq!(text(&harness), "theirs\n");
    go_back(&harness, &handle, first).await;
    assert_refused(&harness, &handle, CHANGED).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_script_cut_off_by_a_crash_may_have_seen_any_file() {
    let (mut harness, handle) = session().await;
    fs::write(harness.folder().join("b.txt"), "b").expect("file");
    let rule = Rule::new(Target::ParentCompleted, Fault::HangBefore);
    harness.store.arm(Arc::clone(&rule));
    harness.provider.push(script_round("c", read("one\n")));
    let item = enqueue(&handle, "go").await;
    timeout(WAIT, rule.hit.notified()).await.expect("in time");
    harness.crash().await;
    put(&harness, "theirs\n");
    let (handle, _exit) = harness.start().await;
    harness.wait_item(item, ItemState::is_terminal).await;
    harness.provider.clear();
    assert_refused(&harness, &handle, UNKNOWN).await;
    // A script that stores what it saw does not make the lost part known.
    let other = json!({ "files": [["read", "b.txt", "b"]] });
    run(&harness, &handle, other).await;
    assert_refused(&harness, &handle, UNKNOWN).await;
    run(&harness, &handle, read("theirs\n")).await;
    assert_written(&harness, &handle).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_summary_does_not_make_an_old_read_safe_to_write_from() {
    let (harness, handle) = session().await;
    for text in ["one\n", "one\n"] {
        harness.provider.push(script_round("c", read(text)));
        harness.provider.push(text_round(&"x".repeat(6_000)));
        let item = enqueue(&handle, "go").await;
        ended(&harness, &handle, item).await;
    }
    harness.provider.push(text_round(SUMMARY));
    let summarise = TurnPayload::Summarise { focus: None };
    let item = try_submit(&handle, turn_lane(summarise)).await;
    let row = harness.wait_item(item.expect("queued"), ItemState::is_terminal);
    assert_eq!(row.await.state(), &ItemState::Succeeded);
    put(&harness, "theirs\n");
    assert_refused(&harness, &handle, CHANGED).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fresh_start_with_a_plan_knows_what_the_planning_read() {
    let (harness, handle) = session().await;
    let planning = json!({ "plan": "1. Change a.txt.", "files": [["read", "a.txt", "one\n"]] });
    harness.provider.push(script_round("plan", planning));
    harness.provider.push(text_round("Here is the plan."));
    let item = enqueue_command(&handle, planning_command()).await;
    let leaf = ended(&harness, &handle, item).await;
    let events = session_events(&handle).await;
    let plan = proposed(&events).pop().expect("a plan").plan_id;
    put(&harness, "theirs\n");
    harness.provider.push(script_round("c", overwrite()));
    harness.provider.push(text_round("done"));
    let item = accept(&handle, plan, leaf, PlanStart::Fresh).await;
    refused(&harness, item, CHANGED).await;
}
