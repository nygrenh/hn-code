//! The round loop: text rounds, tool rounds, limits, policy and write-ahead order.

use std::{sync::Arc, time::Duration};

use agent::{ChatMessage, FinishReason, ModelEvent, re_exports::CancellationToken};
use hn_code_turn_engine::{Outcome, TurnDelta, TurnFact, TurnPhase};
use session::{
    ToolDecision,
    re_exports::{FailureClass, Mode, ModelCallStatus, ToolStatus},
};

use crate::{deadlines::class, fixtures::*};

#[tokio::test(start_paused = true)]
async fn text_round_completes_with_one_block_and_deltas() {
    let provider = FakeProvider::new(vec![text_round("hello")]);
    let port = FakePort::new("hi");
    let report = run_default(&provider, Vec::new(), &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(report.rounds, 1);
    let kinds: Vec<&str> = port
        .facts()
        .iter()
        .map(|fact| match fact {
            TurnFact::RoundStarted { .. } => "round_started",
            TurnFact::BlockStarted { .. } => "block_started",
            TurnFact::BlockCompleted { .. } => "block_completed",
            TurnFact::RoundCompleted { .. } => "round_completed",
            _ => "other",
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "round_started",
            "block_started",
            "block_completed",
            "round_completed"
        ]
    );
    assert!(matches!(
        port.deltas().as_slice(),
        [
            TurnDelta::Phase {
                round: 1,
                phase: TurnPhase::WaitingForModel,
            },
            TurnDelta::Phase {
                round: 1,
                phase: TurnPhase::Streaming,
            },
            TurnDelta::Block { text, .. },
        ] if text == "hello"
    ));
    let request = &provider.requests()[0];
    assert_eq!(request.call().round(), 1);
    assert_eq!(request.system(), Some("be brief"));
    assert!(matches!(&request.messages()[0], ChatMessage::User { text } if *text == opened("hi")));
}

#[tokio::test(start_paused = true)]
async fn tool_round_then_final_text_round_sends_the_tool_result_back() {
    let watched = Arc::new(FakePort::new("hi"));
    let tool = Arc::new(
        FakeTool::new(
            "read",
            read_effects(),
            Duration::from_secs(5),
            Behavior::Reply("file body"),
        )
        .watching(watched.clone()),
    );
    let provider = FakeProvider::new(vec![tool_round("c1", "read"), text_round("done")]);
    let report = run_default(&provider, vec![tool.clone()], &watched).await;
    assert!(
        matches!(report.outcome, Outcome::Completed { .. }),
        "{report:?}"
    );
    assert_eq!(report.rounds, 2);
    assert_eq!(completed_statuses(&watched), [ToolStatus::Ok]);
    // Write-ahead: ToolCallStarted was acked before the tool ran.
    let facts = watched.facts();
    let started_at = facts
        .iter()
        .position(|f| {
            matches!(
                f,
                TurnFact::ToolCallStarted {
                    deadline_class: event_records::ToolDeadline::Native,
                    ..
                }
            )
        })
        .expect("started");
    let invoked_with = tool.invoked.lock().expect("lock")[0];
    assert_eq!(invoked_with, started_at + 1);
    let requested = facts.iter().find_map(|f| match f {
        TurnFact::ToolCallRequested {
            decision,
            round,
            origin: origin @ event_records::ToolOrigin::Script { .. },
            ..
        } => Some((*decision, *round, origin.ordinal())),
        _ => None,
    });
    assert_eq!(requested, Some((ToolDecision::AutoAllowed, 1, 0)));
    let second = &provider.requests()[1];
    assert_eq!(second.call().round(), 2);
    let messages = second.messages();
    assert!(
        matches!(&messages[1], ChatMessage::Assistant { tool_calls, .. } if tool_calls.len() == 1)
    );
    assert!(
        matches!(&messages[2], ChatMessage::ToolResult { content, .. } if content == "ok; 1 inner call\nfile body")
    );
    let output = watched
        .deltas()
        .into_iter()
        .any(|d| matches!(d, TurnDelta::ToolOutput { data, .. } if data == b"working"));
    assert!(output);
}

#[tokio::test(start_paused = true)]
async fn round_started_is_committed_before_the_provider_is_called() {
    let provider = FakeProvider::new(vec![text_round("x")]);
    let port = FakePort::new("hi");
    port.edit(|state| {
        state.fail_commit = Some(|fact| matches!(fact, TurnFact::RoundStarted { .. }))
    });
    let report = run_default(&provider, Vec::new(), &port).await;
    assert_eq!(class(&report), FailureClass::Internal);
    assert!(
        provider.requests().is_empty(),
        "no provider call without an ack"
    );
}

#[tokio::test(start_paused = true)]
async fn tool_rounds_have_no_count_limit() {
    let tool = Arc::new(FakeTool::new(
        "read",
        read_effects(),
        Duration::from_secs(5),
        Behavior::Reply("ok"),
    ));
    let mut scripts: Vec<_> = (0..100).map(|_| tool_round("c1", "read")).collect();
    scripts.push(text_round("done"));
    let provider = FakeProvider::new(scripts);
    let port = FakePort::new("hi");
    let report = run_default(&provider, vec![tool.clone()], &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(report.rounds, 101);
    assert_eq!(tool.invoked.lock().expect("lock").len(), 100);
}

#[tokio::test(start_paused = true)]
async fn unknown_tool_is_refused_in_every_mode_and_the_model_sees_it() {
    for mode in [Mode::Ask, Mode::Plan, Mode::Agent] {
        let provider = FakeProvider::new(vec![
            {
                let mut steps = tool_steps("c1", "ghost", "{}");
                steps.push(finish(FinishReason::ToolUse));
                steps
            },
            text_round("ok"),
        ]);
        let port = FakePort::with_mode("hi", mode);
        let report = run(
            &provider,
            Vec::new(),
            &port,
            spec(mode, Default::default()),
            CancellationToken::new(),
        )
        .await;
        assert!(
            matches!(report.outcome, Outcome::Completed { .. }),
            "{mode:?}"
        );
        assert_eq!(report.rounds, 2, "{mode:?}");
        let requested: Vec<_> = port
            .facts()
            .into_iter()
            .filter_map(|fact| match fact {
                TurnFact::ToolCallRequested {
                    effects, decision, ..
                } => Some((effects, decision)),
                _ => None,
            })
            .collect();
        let external = event_records::EffectSet::default();
        assert_eq!(
            requested,
            [(external, ToolDecision::NotPermitted)],
            "{mode:?}"
        );
        assert_eq!(
            completed_statuses(&port),
            [ToolStatus::NotPermitted],
            "{mode:?}"
        );
        let requests = provider.requests();
        match requests[1].messages().last().expect("messages") {
            ChatMessage::ToolResult { content, .. } => {
                assert!(
                    content.contains("tools are only available inside run_script"),
                    "{mode:?}: {content}"
                );
            }
            other => panic!("{mode:?}: expected a tool result, got {other:?}"),
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_write_is_not_permitted_in_each_read_only_mode() {
    for mode in [Mode::Ask, Mode::Plan] {
        let tool = Arc::new(FakeTool::new(
            "write",
            write_effects(),
            Duration::from_secs(5),
            Behavior::Reply("ok"),
        ));
        let mut direct = tool_steps("c2", "write", "{}");
        direct.push(finish(FinishReason::ToolUse));
        let provider = FakeProvider::new(vec![tool_round("c1", "write"), direct, text_round("ok")]);
        let port = FakePort::with_mode("hi", mode);
        let report = run(
            &provider,
            vec![tool.clone()],
            &port,
            spec(mode, Default::default()),
            CancellationToken::new(),
        )
        .await;
        assert!(matches!(report.outcome, Outcome::Completed { .. }));
        let requests = provider.requests();
        assert_eq!(requests[0].tools().len(), 1);
        let refused = |status: &&ToolStatus| **status == ToolStatus::NotPermitted;
        // The script's own call and the direct one; the script around the first is an error.
        assert_eq!(completed_statuses(&port).iter().filter(refused).count(), 2);
        for request in &requests[1..] {
            let Some(ChatMessage::ToolResult { content, .. }) = request.messages().last() else {
                panic!("{mode:?}: expected a tool result");
            };
            assert!(content.contains("not permitted"), "{mode:?}: {content}");
        }
        assert!(tool.invoked.lock().expect("lock").is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn denied_approval_completes_the_call_denied_without_running_it() {
    let tool = Arc::new(FakeTool::new(
        "write",
        write_effects(),
        Duration::from_secs(5),
        Behavior::Reply("ok"),
    ));
    let provider = FakeProvider::new(vec![tool_round("c1", "write"), text_round("ok")]);
    let port = FakePort::new("hi");
    let report = run_default(&provider, vec![tool.clone()], &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(completed_statuses(&port), [ToolStatus::Denied]);
    assert_eq!(port.state.lock().expect("lock").approvals.len(), 1);
    assert!(tool.invoked.lock().expect("lock").is_empty());
}

#[tokio::test(start_paused = true)]
async fn workspace_busy_at_tool_start_completes_the_call_and_continues() {
    let tool = Arc::new(FakeTool::new(
        "read",
        read_effects(),
        Duration::from_secs(5),
        Behavior::Reply("ok"),
    ));
    let provider = FakeProvider::new(vec![tool_round("c1", "read"), text_round("ok")]);
    let port = FakePort::new("hi");
    port.edit(|state| state.busy = Some(hn_code_turn_engine::ErrorKind::WorkspaceBusy));
    let report = run_default(&provider, vec![tool.clone()], &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(completed_statuses(&port), [ToolStatus::WorkspaceBusy]);
    assert!(tool.invoked.lock().expect("lock").is_empty());
}

#[tokio::test(start_paused = true)]
async fn tool_port_error_fails_the_turn_with_its_class() {
    let tool = Arc::new(FakeTool::new(
        "read",
        read_effects(),
        Duration::from_secs(5),
        Behavior::Fail(agent::ErrorKind::Workspace),
    ));
    let provider = FakeProvider::new(vec![tool_round("c1", "read")]);
    let port = FakePort::new("hi");
    let report = run_default(&provider, vec![tool], &port).await;
    assert_eq!(class(&report), FailureClass::WorkspaceError);
    assert_eq!(completed_statuses(&port), [ToolStatus::Error]);
}

#[tokio::test(start_paused = true)]
async fn max_tokens_finish_drops_tool_calls_unrun() {
    let mut steps = tool_steps("c1", "read", "{\"pa");
    steps.push(finish(FinishReason::MaxTokens));
    let tool = Arc::new(FakeTool::new(
        "read",
        read_effects(),
        Duration::from_secs(5),
        Behavior::Reply("ok"),
    ));
    let provider = FakeProvider::new(vec![steps]);
    let port = FakePort::new("hi");
    let report = run_default(&provider, vec![tool.clone()], &port).await;
    assert!(
        matches!(report.outcome, Outcome::Completed { finish } if finish == session::re_exports::FinishReason::MaxTokens)
    );
    assert!(tool.invoked.lock().expect("lock").is_empty());
    assert!(
        !port
            .facts()
            .iter()
            .any(|f| matches!(f, TurnFact::ToolCallRequested { .. }))
    );
}

#[tokio::test(start_paused = true)]
async fn stream_contract_violations_fail_provider_invalid_response() {
    let violations: Vec<Vec<Step>> = vec![
        vec![delta(0, "no block")],
        vec![start(0)],
        vec![finish(FinishReason::ToolUse)],
        {
            let mut steps = tool_steps("c1", "read", "{}");
            steps.extend(tool_steps("c1", "read", "{}"));
            steps
        },
        vec![Step::Event(ModelEvent::ToolCallEnd {
            call_id: call_id("nope"),
        })],
    ];
    for steps in violations {
        let provider = FakeProvider::new(vec![steps]);
        let port = FakePort::new("hi");
        let report = run_default(&provider, Vec::new(), &port).await;
        assert_eq!(class(&report), FailureClass::ProviderInvalidResponse);
        let failed_round = port.facts().iter().any(|f| {
            matches!(
                f,
                TurnFact::RoundCompleted {
                    status: ModelCallStatus::Error,
                    ..
                }
            )
        });
        assert!(failed_round);
    }
}

#[tokio::test(start_paused = true)]
async fn block_over_max_block_bytes_ends_and_a_new_block_starts() {
    let provider = FakeProvider::new(vec![vec![
        start(0),
        delta(0, "abcdefghij"),
        finish(FinishReason::EndTurn),
    ]]);
    let port = FakePort::new("hi");
    let config = config(|p| p.max_block_bytes = 4);
    let report = run(
        &provider,
        Vec::new(),
        &port,
        spec(Mode::Agent, config),
        CancellationToken::new(),
    )
    .await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    let texts: Vec<String> = port
        .facts()
        .into_iter()
        .filter_map(|fact| match fact {
            TurnFact::BlockCompleted { text, .. } => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(texts, ["abcd", "efgh", "ij"]);
    let ordinals: Vec<u32> = port
        .facts()
        .into_iter()
        .filter_map(|fact| match fact {
            TurnFact::BlockStarted { ordinal, .. } => Some(ordinal),
            _ => None,
        })
        .collect();
    assert_eq!(ordinals, [0, 1, 2]);
}

#[tokio::test(start_paused = true)]
async fn many_tool_calls_in_a_round_have_no_count_limit() {
    let mut steps: Vec<_> = (0..200)
        .flat_map(|index| tool_steps(&format!("c{index}"), "read", "{}"))
        .collect();
    steps.push(finish(FinishReason::ToolUse));
    let provider = FakeProvider::new(vec![steps, text_round("done")]);
    let port = FakePort::new("hi");
    let report = run_default(&provider, Vec::new(), &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
}

#[tokio::test(start_paused = true)]
async fn tool_call_bookkeeping_is_bounded_by_bytes() {
    let steps: Vec<_> = (0..40_000)
        .flat_map(|index| tool_steps(&format!("c{index}"), "read", ""))
        .collect();
    let provider = FakeProvider::new(vec![steps]);
    let port = FakePort::new("hi");
    let report = run_default(&provider, Vec::new(), &port).await;
    assert_eq!(class(&report), FailureClass::ProviderInvalidResponse);
}
