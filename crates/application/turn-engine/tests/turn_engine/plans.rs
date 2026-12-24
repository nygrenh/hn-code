//! Proposing a plan from a script, and the note of the turn that carries one out.
use std::time::Duration;

use agent::{ChatMessage, FinishReason};
use hn_code_turn_engine::{ContextBudget, TurnConfig, TurnFact};
use runtime_base::CancellationToken;
use session::{
    BranchTurn, MAX_PLAN_BYTES, MAX_PLAN_TITLE_BYTES, PlanDraft, PlanText,
    re_exports::{ItemId, Mode, PlanId, ToolStatus, TurnId},
};

use crate::{fixtures::*, tools::last_tool_result};

/// What a turn that carries out a plan is told when the root shows the plan.
pub const CARRY_OUT_ABOVE: &str = "[Note from the system: the user accepted the plan above. Carry \
it out. The project may have changed since the plan was made, so check before you edit. If the \
plan turns out to be wrong, say so and stop before doing something different.]";

fn proposing(plans: &[(&str, &str)]) -> FakeProvider {
    let source = serde_json::to_string(plans).expect("source");
    let args = serde_json::json!({ "code": format!("propose:{source}") }).to_string();
    let mut steps = tool_steps("parent", "run_script", &args);
    steps.push(finish(FinishReason::ToolUse));
    FakeProvider::new(vec![steps, text_round("done")])
}

/// How the script ended and the plan stored with that.
fn ended(port: &FakePort) -> (ToolStatus, Option<PlanDraft>) {
    let ended = port.facts().into_iter().find_map(|fact| match fact {
        TurnFact::ToolCallCompleted { status, plan, .. } => Some((status, plan)),
        _ => None,
    });
    ended.expect("the script ended")
}

async fn propose(mode: Mode, plans: &[(&str, &str)]) -> (ToolStatus, Option<PlanDraft>, String) {
    let provider = proposing(plans);
    let port = FakePort::with_mode("hi", mode);
    let spec = spec(mode, TurnConfig::default());
    run(&provider, Vec::new(), &port, spec, CancellationToken::new()).await;
    let (status, plan) = ended(&port);
    (status, plan, last_tool_result(&provider))
}

#[tokio::test(start_paused = true)]
async fn a_plan_is_stored_with_the_success_of_its_script() {
    let (status, plan, _) = propose(Mode::Plan, &[("Add retry", "Do it.")]).await;
    assert_eq!(status, ToolStatus::Ok);
    let plan = plan.expect("a plan");
    assert_eq!((plan.title(), plan.body()), ("Add retry", "Do it."));
}

#[tokio::test(start_paused = true)]
async fn other_modes_take_no_plan() {
    for mode in [Mode::Agent, Mode::Ask] {
        let (_, plan, said) = propose(mode, &[("Add retry", "Do it.")]).await;
        assert_eq!(plan, None, "{mode:?}");
        assert!(said.contains("no plans here"), "{said}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_script_proposes_one_plan() {
    let (_, plan, said) = propose(Mode::Plan, &[("First", "a"), ("Second", "b")]).await;
    assert_eq!(plan.expect("the first").title(), "First");
    assert!(said.contains("already proposed a plan"), "{said}");
}

#[tokio::test(start_paused = true)]
async fn a_plan_that_cannot_be_stored_is_refused_with_its_size() {
    let largest = "é".repeat(MAX_PLAN_BYTES / 2);
    let over = format!("{largest}x");
    let title = "t".repeat(MAX_PLAN_TITLE_BYTES + 1);
    for (title, plan, why) in [
        (
            "a",
            over.as_str(),
            "the plan is 24577 bytes and the limit is 24576; shorten it",
        ),
        (
            &title,
            "b",
            "the title is 201 bytes and the limit is 200; shorten it",
        ),
        (" ", "b", "the title is empty"),
        ("a", "\n", "the plan is empty"),
    ] {
        // A refused plan leaves room for a good one.
        let (_, stored, said) = propose(Mode::Plan, &[(title, plan), ("ok", &largest)]).await;
        assert!(said.contains(why), "{said}");
        assert_eq!(stored.expect("the good one").body(), largest);
    }
}

#[tokio::test(start_paused = true)]
async fn a_script_that_does_not_succeed_leaves_no_plan() {
    let (status, plan, _) = propose(Mode::Plan, &[("a", "b"), ("fail", "")]).await;
    assert_eq!((status, plan), (ToolStatus::Error, None));
}

#[tokio::test(start_paused = true)]
async fn a_message_that_cuts_the_script_off_drops_its_plan() {
    let provider = proposing(&[("a", "b")]);
    let port = FakePort::with_mode("hi", Mode::Plan);
    port.edit(|state| {
        state.steer_after_script_start = Some(Steer {
            item: ItemId::from_bytes([200; 16]),
            from_round: 2,
            text: "wait",
        });
    });
    let spec = spec(Mode::Plan, TurnConfig::default());
    run(&provider, Vec::new(), &port, spec, CancellationToken::new()).await;
    assert_eq!(ended(&port), (ToolStatus::Cancelled, None));
}

fn plan() -> PlanText {
    PlanText {
        plan_id: PlanId::from_bytes([3; 16]),
        title: "Tidy up".to_owned(),
        body: "First this, then that.".to_owned(),
    }
}

fn below() -> String {
    let id = PlanId::from_bytes([3; 16]);
    let note = CARRY_OUT_ABOVE.replace("the plan above", "the plan below");
    format!("{note}\n\n<plan {id}>\nTidy up\n\nFirst this, then that.\n</plan {id}>")
}

/// A planning turn, the work, and a question after it.
fn talk(note: &str) -> Vec<BranchTurn> {
    let id = |n: u8| TurnId::from_bytes([n; 16]);
    let mut turns = [
        user_turn(id(1), "plan it"),
        user_turn(id(2), note),
        user_turn(id(3), "why?"),
    ];
    turns[0].turn.mode = Mode::Plan;
    turns[1].turn.plan_id = Some(plan().plan_id);
    turns[1].plan = Some(plan());
    turns.into()
}

fn users(assembly: &Assembly) -> Vec<String> {
    let messages = assembly.messages().into_iter();
    let texts = messages.filter_map(|message| match message {
        ChatMessage::User { text } => Some(text),
        _ => None,
    });
    texts.collect()
}

#[test]
fn the_work_opens_with_the_whole_plan_and_the_users_note() {
    for note in ["", "be quick"] {
        let sent = users(&Assembly::of(talk(note)));
        let separator = if note.is_empty() { "" } else { "\n\n" };
        let expected = format!("{WORK_NOTE}\n\n{}{separator}{note}", below());
        assert_eq!(sent[1..], [expected, "why?".to_owned()]);
    }
}

#[test]
fn a_covered_opening_shows_no_plan() {
    let mut turns = talk("be quick");
    turns.remove(0);
    turns[0].covered_rounds = 1;
    turns[0].messages.clear();
    turns[0].plan = None;
    let sent = users(&Assembly::of(turns));
    assert!(
        sent.iter().all(|text| !text.contains("the plan")),
        "{sent:?}"
    );
}

#[test]
fn trimming_counts_the_plan() {
    let mut assembly = Assembly::of(talk("be quick"));
    let opening = format!("{WORK_NOTE}\n\n{}\n\nbe quick", below());
    let two = (opening.len() + "why?".len()) as u64 + LEFT_OUT_BYTES;
    assembly.budget = ContextBudget::new(two);
    assert_eq!(users(&assembly), [left_out(&opening), "why?".to_owned()]);
    assembly.budget = ContextBudget::new(two - 1);
    assert_eq!(users(&assembly), [left_out(&opened("why?"))]);
}

#[tokio::test(start_paused = true)]
async fn a_spent_budget_drops_the_plan() {
    let provider = proposing(&[("a", "b"), ("wait", "")]);
    let port = FakePort::with_mode("hi", Mode::Plan);
    let config = config(|parts| parts.turn_active_budget = Duration::from_secs(5));
    let spec = spec(Mode::Plan, config);
    run(&provider, Vec::new(), &port, spec, CancellationToken::new()).await;
    let (status, plan) = ended(&port);
    assert_ne!(status, ToolStatus::Ok);
    assert_eq!(plan, None);
}
