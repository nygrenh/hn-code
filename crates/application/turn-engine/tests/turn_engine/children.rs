//! Concurrent script children: order, sibling outcomes, budgets and refusals.

use std::{sync::Arc, time::Duration};

use agent::{EffectSet, FinishReason, re_exports::CancellationToken};
use hn_code_turn_engine::{
    ApprovalCancel, ApprovalVerdict, Outcome, TurnConfigParts, TurnFact, TurnReport,
};
use session::re_exports::{Mode, ToolCallId, ToolStatus};
use tokio::time::{Instant, sleep};

use crate::{fixtures::*, tools::last_tool_result};

const SECOND: Duration = Duration::from_secs(1);

fn tool(name: &str, effects: EffectSet, behavior: Behavior) -> Arc<FakeTool> {
    Arc::new(FakeTool::new(name, effects, 60 * SECOND, behavior))
}

/// One round with a script that logs what its calls returned, then a text round.
pub fn log_provider(calls: &[(&str, &str)]) -> FakeProvider {
    let source = serde_json::to_string(calls).expect("source");
    let args = serde_json::json!({ "code": format!("log:{source}") }).to_string();
    let mut steps = tool_steps("parent", "run_script", &args);
    steps.push(finish(FinishReason::ToolUse));
    FakeProvider::new(vec![steps, text_round("done")])
}

async fn run_with(
    provider: &FakeProvider,
    tools: Vec<Arc<dyn agent::Tool>>,
    port: &FakePort,
    change: impl FnOnce(&mut TurnConfigParts),
) -> TurnReport {
    let spec = spec(Mode::Agent, config(change));
    run(provider, tools, port, spec, CancellationToken::new()).await
}

/// Name, status and started flag of every child, in ordinal order.
fn children(port: &FakePort) -> Vec<(String, ToolStatus, bool)> {
    let facts = port.facts();
    let ended = |id: ToolCallId| {
        facts.iter().find_map(|fact| match fact {
            TurnFact::ToolCallCompleted {
                tool_call, status, ..
            } if *tool_call == id => Some(*status),
            _ => None,
        })
    };
    let started = |id: ToolCallId| {
        facts.iter().any(
            |fact| matches!(fact, TurnFact::ToolCallStarted { tool_call, .. } if *tool_call == id),
        )
    };
    let mut next = 0;
    facts
        .iter()
        .filter_map(|fact| match fact {
            TurnFact::ToolCallRequested {
                tool_call,
                tool_name,
                origin: event_records::ToolOrigin::Script { ordinal, .. },
                ..
            } => {
                assert_eq!(*ordinal, next, "ordinals are contiguous");
                next += 1;
                let status = ended(*tool_call).expect("child closed");
                Some((tool_name.as_str().to_owned(), status, started(*tool_call)))
            }
            _ => None,
        })
        .collect()
}

fn parent_status(port: &FakePort) -> ToolStatus {
    port.facts()
        .iter()
        .find_map(|fact| match fact {
            TurnFact::ToolCallCompleted {
                status,
                child_digest: Some(_),
                ..
            } => Some(*status),
            _ => None,
        })
        .expect("parent closed")
}

#[tokio::test(start_paused = true)]
async fn children_finish_out_of_order_and_are_admitted_one_at_a_time() {
    let provider = log_provider(&[("slow", "{}"), ("fast", "{}"), ("middle", "{}")]);
    let port = FakePort::new("hi");
    let sleeper = |name, secs| tool(name, read_effects(), Behavior::SleepReply(secs * SECOND));
    let tools: Vec<Arc<dyn agent::Tool>> = vec![
        sleeper("slow", 20),
        sleeper("fast", 1),
        sleeper("middle", 5),
    ];
    let report = run_default(&provider, tools, &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(report.wall, 20 * SECOND, "children overlap");
    assert_eq!(children(&port).len(), 3);
    port.edit(|state| assert_eq!(state.requests_in_flight, (0, 1)));
    assert_eq!(
        last_tool_result(&provider),
        "ok; 3 inner calls\n[stdout]\nprinted\n#1 Ok\n#2 Ok\n#0 Ok"
    );
}

/// A sibling in every phase, and one whose approval ends the script after 3 seconds.
fn phases(port: &FakePort, last: ApprovalVerdict) -> (FakeProvider, Vec<Arc<dyn agent::Tool>>) {
    port.edit(|state| {
        let mut set = |name, secs, verdict| {
            state.tool_approvals.insert(name, (secs * SECOND, verdict));
        };
        set("edit", 1, ApprovalVerdict::Approved);
        set("run_command", 1, ApprovalVerdict::Approved);
        set("pending", 500, ApprovalVerdict::Approved);
        set("last", 3, last);
    });
    let provider = log_provider(&[
        ("read", "{}"),
        ("edit", "{}"),
        ("run_command", "{}"),
        ("pending", "{}"),
        ("last", "{}"),
    ]);
    let tools: Vec<Arc<dyn agent::Tool>> = vec![
        tool("read", read_effects(), Behavior::HonourCancel),
        tool("edit", write_effects(), Behavior::Stubborn(5 * SECOND)),
        tool("run_command", process_effects(), Behavior::HonourCancel),
        tool("pending", write_effects(), Behavior::Reply("no")),
        tool("last", write_effects(), Behavior::Reply("no")),
    ];
    (provider, tools)
}

#[tokio::test(start_paused = true)]
async fn a_denial_ends_each_sibling_by_its_phase() {
    for (verdict, status) in [
        (ApprovalVerdict::Denied { reason: None }, ToolStatus::Denied),
        (ApprovalVerdict::TimedOut, ToolStatus::ApprovalTimedOut),
    ] {
        let port = FakePort::new("hi");
        let (provider, tools) = phases(&port, verdict);
        let report = run_default(&provider, tools, &port).await;
        assert!(matches!(report.outcome, Outcome::Completed { .. }));
        let want = [
            ("read", ToolStatus::Cancelled, true),
            ("edit", ToolStatus::Ok, true),
            ("run_command", ToolStatus::Cancelled, true),
            ("pending", ToolStatus::Cancelled, false),
            ("last", status, false),
        ];
        assert_eq!(
            children(&port),
            want.map(|(name, status, started)| (name.to_owned(), status, started))
        );
        assert_eq!(parent_status(&port), ToolStatus::Error);
        // The edit ran to its end, six seconds in.
        assert_eq!(report.wall, 6 * SECOND);
        let text = last_tool_result(&provider);
        assert!(
            text.contains("[stdout before error]\nprinted\nscript ended: last: "),
            "{text}"
        );
        assert!(text.contains("5 made, 3 started; 1 ok, 1 "), "{text}");
    }
}

#[tokio::test(start_paused = true)]
async fn stop_and_budget_close_every_phase_under_one_drain_deadline() {
    for stop in [true, false] {
        let port = FakePort::new("hi");
        let (provider, mut tools) = phases(&port, ApprovalVerdict::Approved);
        // Approval waits pause the budget, so its case leaves none open for long.
        if !stop {
            port.edit(|state| {
                state
                    .tool_approvals
                    .insert("pending", (SECOND, ApprovalVerdict::Approved));
                state
                    .tool_approvals
                    .insert("last", (SECOND, ApprovalVerdict::Approved));
            });
            tools[3] = tool("pending", write_effects(), Behavior::Stubborn(4 * SECOND));
        }
        let cancel = CancellationToken::new();
        let config = config(|parts| {
            parts.turn_active_budget = 3 * SECOND;
            parts.stop_drain_deadline = 10 * SECOND;
        });
        let turn = run(
            &provider,
            tools,
            &port,
            spec(Mode::Agent, config),
            cancel.clone(),
        );
        let stopper = async {
            sleep(3 * SECOND).await;
            if stop {
                cancel.cancel();
            }
        };
        let (report, ()) = tokio::join!(turn, stopper);
        assert_eq!(matches!(report.outcome, Outcome::Stopped { .. }), stop);
        assert!(!report.drain_timed_out);
        assert!(report.wall <= 6 * SECOND, "{:?}", report.wall);
        assert_eq!(children(&port)[1].1, ToolStatus::Ok, "the edit finished");
        assert_eq!(children(&port)[0].1, ToolStatus::Cancelled);
        assert_eq!(parent_status(&port), ToolStatus::Cancelled);
        assert_eq!(provider.requests().len(), 1);
    }
}

/// Runs a script whose approval still pends when `end` cuts it off; returns why it was cancelled.
async fn cancelled_approval(end: Option<ApprovalVerdict>, budget: bool) -> ApprovalCancel {
    let port = FakePort::new("hi");
    let mut names = vec![("pending", "{}")];
    if end.is_some() {
        names.push(("last", "{}"));
    }
    port.edit(|state| {
        let slow = (500 * SECOND, ApprovalVerdict::Approved);
        state.tool_approvals.insert("pending", slow);
        if let Some(verdict) = end {
            state.tool_approvals.insert("last", (SECOND, verdict));
        }
        // A budget pauses once the approval pends, so it expires while that commits.
        if budget {
            state.approval_commit_delay = 4 * SECOND;
        }
    });
    let provider = log_provider(&names);
    let tools: Vec<Arc<dyn agent::Tool>> = vec![
        tool("pending", write_effects(), Behavior::Reply("no")),
        tool("last", write_effects(), Behavior::Reply("no")),
    ];
    let cancel = CancellationToken::new();
    let config = config(|parts| {
        parts.stop_drain_deadline = 10 * SECOND;
        if budget {
            parts.turn_active_budget = 3 * SECOND;
        }
    });
    let stops = !budget && names.len() == 1;
    let turn = run(
        &provider,
        tools,
        &port,
        spec(Mode::Agent, config),
        cancel.clone(),
    );
    let (report, ()) = tokio::join!(turn, async {
        sleep(3 * SECOND).await;
        if stops {
            cancel.cancel();
        }
    });
    assert_eq!(matches!(report.outcome, Outcome::Stopped { .. }), stops);
    if budget {
        let Outcome::Failed { failure, .. } = &report.outcome else {
            panic!("the budget fails the turn: {:?}", report.outcome);
        };
        assert_eq!(
            failure.class,
            session::re_exports::FailureClass::TurnBudgetExceeded
        );
        assert!(!cancel.is_cancelled(), "a budget is not a stop");
    }
    let mut reasons = Vec::new();
    port.edit(|state| reasons.extend(state.cancelled_approvals.values().copied()));
    assert_eq!(reasons.len(), 1);
    reasons[0]
}

#[tokio::test(start_paused = true)]
async fn a_pending_approval_is_cancelled_by_what_ended_its_script() {
    let denied = ApprovalVerdict::Denied { reason: None };
    assert_eq!(
        cancelled_approval(Some(denied), false).await,
        ApprovalCancel::ParentAbort
    );
    assert_eq!(
        cancelled_approval(None, false).await,
        ApprovalCancel::TurnHalt
    );
    assert_eq!(
        cancelled_approval(None, true).await,
        ApprovalCancel::TurnHalt
    );
}

#[tokio::test(start_paused = true)]
async fn a_child_that_never_ends_costs_one_drain_deadline() {
    let port = FakePort::new("hi");
    let provider = log_provider(&[("hung", "{}"), ("slow", "{}")]);
    let tools: Vec<Arc<dyn agent::Tool>> = vec![
        tool("hung", read_effects(), Behavior::Hang),
        tool("slow", read_effects(), Behavior::Stubborn(4 * SECOND)),
    ];
    let cancel = CancellationToken::new();
    let config = config(|parts| parts.stop_drain_deadline = 10 * SECOND);
    let turn = run(
        &provider,
        tools,
        &port,
        spec(Mode::Agent, config),
        cancel.clone(),
    );
    let begun = Instant::now();
    let (report, ()) = tokio::join!(turn, async {
        sleep(2 * SECOND).await;
        cancel.cancel();
    });
    assert!(matches!(
        report.outcome,
        Outcome::Stopped {
            drain_timed_out: true,
            ..
        }
    ));
    assert_eq!(begun.elapsed(), 12 * SECOND);
    let closed = completed_statuses(&port);
    assert_eq!(
        closed,
        [ToolStatus::Cancelled],
        "only the slow child closed"
    );
}

#[tokio::test(start_paused = true)]
async fn an_inner_deadline_times_out_the_script_and_the_turn_goes_on() {
    let port = FakePort::new("hi");
    let provider = log_provider(&[("late", "{}"), ("read", "{}")]);
    let late = FakeTool::new("late", read_effects(), 2 * SECOND, Behavior::HonourDeadline);
    let tools: Vec<Arc<dyn agent::Tool>> = vec![
        Arc::new(late),
        tool("read", read_effects(), Behavior::HonourCancel),
    ];
    let report = run_default(&provider, tools, &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    let statuses: Vec<ToolStatus> = children(&port).iter().map(|child| child.1).collect();
    assert_eq!(statuses, [ToolStatus::TimedOut, ToolStatus::Cancelled]);
    assert_eq!(parent_status(&port), ToolStatus::TimedOut);
    let text = last_tool_result(&provider);
    assert!(
        text.starts_with("tool call timed out; 2 inner calls"),
        "{text}"
    );
    assert!(text.contains("late ran past its deadline of 2 s"), "{text}");
}

#[tokio::test(start_paused = true)]
async fn bad_arguments_are_refused_without_ending_the_script() {
    let port = FakePort::new("hi");
    let schema = r#"{"type":"object","properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false}"#;
    let read = FakeTool::new("read", read_effects(), SECOND, Behavior::Reply("ok"));
    let provider = log_provider(&[
        ("read", "[1]"),
        ("read", "{}"),
        ("read", r#"{"path":1}"#),
        ("read", r#"{"path":"a"}"#),
    ]);
    let report = run_default(&provider, vec![Arc::new(read.with_schema(schema))], &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(children(&port).len(), 1, "refused calls have no child");
    assert_eq!(parent_status(&port), ToolStatus::Ok);
    let text = last_tool_result(&provider);
    assert!(text.contains("refused InvalidRequest: read: arguments must be a JSON object"));
    assert!(text.contains("read: missing required argument 'path'"));
    assert!(text.contains("read: argument 'path' must be string, not number"));
    assert!(text.ends_with("#0 Ok"), "{text}");
}

#[tokio::test(start_paused = true)]
async fn many_open_calls_pass_the_intent_budget_with_a_catchable_error() {
    let port = FakePort::new("hi");
    let least = agent::MAX_TOOL_ARGS_BYTES + 1024;
    let args = serde_json::json!({ "code": format!("repeat:{}", least / 1026 + 2) });
    let mut steps = tool_steps("parent", "run_script", &args.to_string());
    steps.push(finish(FinishReason::ToolUse));
    let provider = FakeProvider::new(vec![steps, text_round("done")]);
    let waits = tool("read", read_effects(), Behavior::SleepReply(SECOND));
    let report = run_with(&provider, vec![waits], &port, |parts| {
        parts.max_pending_intent_bytes = least;
    })
    .await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(children(&port).len(), least / 1026);
    let text = last_tool_result(&provider);
    assert!(
        text.contains("refused InvalidRequest: too many calls pending, await in smaller batches"),
        "{text}"
    );
    assert_eq!(parent_status(&port), ToolStatus::Ok);
}

#[tokio::test(start_paused = true)]
async fn children_wait_for_result_memory_and_free_what_they_do_not_use() {
    let largest = agent::MAX_RESULT_INLINE_BYTES + agent::MAX_RESULT_STRUCTURE_BYTES;
    let port = FakePort::new("hi");
    let provider = log_provider(&[("read", "{}"); 3]);
    let slow = tool("read", read_effects(), Behavior::SleepReply(SECOND));
    let report = run_with(&provider, vec![slow], &port, |parts| {
        parts.max_result_bytes_in_flight = largest;
    })
    .await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(report.wall, 3 * SECOND, "one child at a time");

    // Small undelivered results leave room, so awaiting in order cannot wedge.
    let port = FakePort::new("hi");
    let calls = [("read", "{}"); 4];
    let mut steps = script_steps("parent", &calls);
    steps.push(finish(FinishReason::ToolUse));
    let provider = FakeProvider::new(vec![steps, text_round("done")]);
    let small = tool("read", read_effects(), Behavior::Bytes(100));
    let report = run_with(&provider, vec![small], &port, |parts| {
        parts.max_result_bytes_in_flight = largest + 1024;
    })
    .await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(children(&port).len(), 4);
}

#[tokio::test(start_paused = true)]
async fn refused_children_teach_and_end_the_script() {
    for (name, mode, want) in [
        (
            "ghost",
            Mode::Agent,
            "unknown tool 'ghost'; available tools: read, write",
        ),
        (
            "run_script",
            Mode::Agent,
            "run_script cannot be called from inside a script",
        ),
        (
            "write",
            Mode::Ask,
            "write: tool is not permitted in this mode",
        ),
    ] {
        let port = FakePort::with_mode("hi", mode);
        let provider = log_provider(&[(name, "{}"), ("read", "{}")]);
        let write = tool("write", write_effects(), Behavior::Reply("no"));
        let tools: Vec<Arc<dyn agent::Tool>> = vec![
            tool("read", read_effects(), Behavior::Reply("ok")),
            write.clone(),
        ];
        let spec = spec(mode, hn_code_turn_engine::TurnConfig::default());
        run(&provider, tools, &port, spec, CancellationToken::new()).await;
        assert_eq!(write.invocations(), 0);
        assert_eq!(
            children(&port)[0],
            (name.to_owned(), ToolStatus::NotPermitted, false)
        );
        assert_eq!(parent_status(&port), ToolStatus::Error);
        let text = last_tool_result(&provider);
        assert!(text.contains(want), "{text}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_native_call_from_the_model_is_told_how_to_call_it() {
    for (name, mode, want) in [
        ("read", Mode::Agent, "use await tools.read()"),
        (
            "write",
            Mode::Ask,
            "and write is not permitted in this mode",
        ),
        ("ghost", Mode::Agent, "unknown tool 'ghost'"),
    ] {
        let mut steps = tool_steps("c1", name, "{}");
        steps.push(finish(FinishReason::ToolUse));
        let provider = FakeProvider::new(vec![steps, text_round("done")]);
        let port = FakePort::with_mode("hi", mode);
        let tools: Vec<Arc<dyn agent::Tool>> = vec![
            tool("read", read_effects(), Behavior::Reply("no")),
            tool("write", write_effects(), Behavior::Reply("no")),
        ];
        let spec = spec(mode, hn_code_turn_engine::TurnConfig::default());
        run(&provider, tools, &port, spec, CancellationToken::new()).await;
        let text = last_tool_result(&provider);
        assert!(text.contains("only available inside run_script"), "{text}");
        assert!(text.contains(want), "{text}");
        assert!(text.ends_with("No tool calls ran."), "{text}");
        assert!(children(&port).is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn valid_source_is_replayed_byte_for_byte() {
    for code in [
        r#"re.sub(r"\d+\\", '"', s)"#,
        "x = \"\"\"a\n'''b'''\n\"\"\"\nf\"{x!r}{{}}\"",
        "await tools.run_command(command='cat <<EOF\\n$HOME `x`\\nEOF')\r\n\t\u{2028}\u{1f600}",
        "def broken(:",
    ] {
        let args = serde_json::json!({ "code": code }).to_string();
        let mut steps = tool_steps("c1", "run_script", &args);
        steps.push(finish(FinishReason::ToolUse));
        let provider = FakeProvider::new(vec![steps, text_round("done")]);
        run_default(&provider, Vec::new(), &FakePort::new("hi")).await;
        let requests = provider.requests();
        let sent = requests[1]
            .messages()
            .iter()
            .find_map(|message| match message {
                agent::ChatMessage::Assistant { tool_calls, .. } => tool_calls.first().cloned(),
                _ => None,
            });
        assert_eq!(sent.expect("call").arguments().as_str(), args);
    }
}

#[tokio::test(start_paused = true)]
async fn prepared_arguments_are_recorded_and_refused_ones_ask_and_run_nothing() {
    let calls = [
        ("run_command", r#"{"spelled":1}"#),
        ("run_command", r#"{"refused":1}"#),
    ];
    let provider = log_provider(&calls);
    let port = FakePort::new("hi");
    port.edit(|state| {
        let approved = (Duration::ZERO, ApprovalVerdict::Approved);
        state.tool_approvals.insert("run_command", approved);
    });
    let runner = tool("run_command", process_effects(), Behavior::Reply("ran"));
    run_default(&provider, vec![runner.clone()], &port).await;
    let facts = port.facts();
    let recorded: Vec<_> = facts
        .iter()
        .filter_map(|fact| match fact {
            TurnFact::ToolCallRequested {
                origin: event_records::ToolOrigin::Script { .. },
                args,
                ..
            }
            | TurnFact::ApprovalRequested { args, .. } => Some(args.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(recorded, ["{}", "{}"], "the call and its approval");
    let diffs: Vec<_> = facts
        .iter()
        .filter_map(|fact| match fact {
            TurnFact::ApprovalRequested { diff, .. } => Some(diff.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(diffs, [Some(new_file())], "the approval carries the diff");
    assert_eq!(runner.invocations(), 1);
    let text = last_tool_result(&provider);
    let refusal = "refused InvalidRequest: run_command: no such folder";
    assert!(text.contains(refusal), "{text}");
}
