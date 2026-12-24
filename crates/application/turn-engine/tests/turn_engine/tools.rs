//! Tool rounds: registry dispatch, mode policy, allow-rules, approvals, deadlines, output.

use std::{sync::Arc, time::Duration};

use agent::{ChatMessage, EffectSet, PolicySubject, re_exports::CancellationToken};
use event_records::{self as records, ToolSubject};
use hn_code_turn_engine::{
    ApprovalVerdict, MAX_DELTA_BYTES, Outcome, TurnConfig, TurnDelta, TurnFact, TurnReport,
};
use session::{
    ToolDecision,
    re_exports::{Effect, Effects, FailureClass, Mode, ToolStatus},
};
use tokio::time::{Instant, sleep};

use crate::{
    deadlines::class,
    fixtures::*,
    stubs::{Matcher, policy_with},
};

fn tool(name: &str, effects: EffectSet, behavior: Behavior) -> Arc<FakeTool> {
    Arc::new(FakeTool::new(
        name,
        effects,
        Duration::from_secs(5),
        behavior,
    ))
}

async fn run_in(
    mode: Mode,
    provider: &FakeProvider,
    tools: Vec<Arc<dyn agent::Tool>>,
    port: &FakePort,
) -> TurnReport {
    run(
        provider,
        tools,
        port,
        spec(mode, TurnConfig::default()),
        CancellationToken::new(),
    )
    .await
}

pub fn last_tool_result(provider: &FakeProvider) -> String {
    let requests = provider.requests();
    let last = requests.last().expect("a later round");
    match last.messages().last().expect("messages") {
        ChatMessage::ToolResult { content, .. } => content.clone(),
        other => panic!("expected a tool result, got {other:?}"),
    }
}

fn output_deltas(port: &FakePort) -> Vec<(u64, Vec<u8>)> {
    port.deltas()
        .into_iter()
        .filter_map(|delta| match delta {
            TurnDelta::ToolOutput { offset, data, .. } => Some((offset, data)),
            _ => None,
        })
        .collect()
}

fn approval_requests(port: &FakePort) -> usize {
    port.facts()
        .iter()
        .filter(|fact| matches!(fact, TurnFact::ApprovalRequested { .. }))
        .count()
}

fn partial_effects(port: &FakePort) -> Vec<Effects> {
    port.facts()
        .iter()
        .filter_map(|fact| match fact {
            TurnFact::ToolCallCompleted {
                partial_effects,
                child_digest: None,
                ..
            } => Some(*partial_effects),
            _ => None,
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_test_tool_shadowing_a_built_in_name_is_dispatched_through_the_registry() {
    let shadow = tool("run_command", read_effects(), Behavior::Reply("shadowed"));
    let provider = FakeProvider::new(vec![tool_round("c1", "run_command"), text_round("ok")]);
    let port = FakePort::new("hi");
    let report = run_default(&provider, vec![shadow.clone()], &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(shadow.invocations(), 1);
    assert_eq!(decisions(&port), [ToolDecision::AutoAllowed]);
    assert_eq!(last_tool_result(&provider), "ok; 1 inner call\nshadowed");
}

#[tokio::test(start_paused = true)]
async fn registered_tool_not_offered_this_turn_is_not_permitted_and_never_invoked() {
    let runner = tool("run_command", process_effects(), Behavior::Reply("ran"));
    let provider = FakeProvider::new(vec![tool_round("c1", "run_command"), text_round("ok")]);
    let port = FakePort::with_mode("hi", Mode::Plan);
    let report = run_in(Mode::Plan, &provider, vec![runner.clone()], &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(provider.requests()[0].tools().len(), 1);
    assert_eq!(decisions(&port), [ToolDecision::NotPermitted]);
    assert_eq!(completed_statuses(&port), [ToolStatus::NotPermitted]);
    assert_eq!(runner.invocations(), 0);
    assert!(!port.facts().iter().any(|fact| matches!(
        fact,
        TurnFact::ToolCallStarted {
            deadline_class: event_records::ToolDeadline::Native,
            ..
        }
    )));
}

#[tokio::test(start_paused = true)]
async fn tools_are_not_offered_when_the_provider_cannot_call_tools() {
    let reader = tool("read", read_effects(), Behavior::Reply("body"));
    let mut provider = FakeProvider::new(vec![tool_round("c1", "read"), text_round("ok")]);
    provider.caps.tool_calls = false;
    let port = FakePort::new("hi");
    let report = run_default(&provider, vec![reader.clone()], &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(completed_statuses(&port), [ToolStatus::NotPermitted]);
    assert_eq!(reader.invocations(), 0);
}

#[tokio::test(start_paused = true)]
async fn mode_by_effect_table_decides_offer_policy_and_execution() {
    use agent::Effect as E;
    let effects = [
        E::ReadWorkspace,
        E::WriteWorkspace,
        E::RunProcess,
        E::Network,
        E::External,
    ];
    for mode in [Mode::Ask, Mode::Plan, Mode::Agent] {
        for effect in effects {
            let probe = tool("probe", EffectSet::from(effect), Behavior::Reply("done"));
            let provider = FakeProvider::new(vec![tool_round("c1", "probe"), text_round("ok")]);
            let port = FakePort::with_mode("hi", mode);
            port.edit(|state| state.approval = Some((Duration::ZERO, ApprovalVerdict::Approved)));
            let report = run_in(mode, &provider, vec![probe.clone()], &port).await;
            assert!(matches!(report.outcome, Outcome::Completed { .. }));
            let offered = !provider.requests()[0].tools().is_empty();
            let (_want_offered, want_decision) = match (mode, effect) {
                (_, E::ReadWorkspace) => (true, ToolDecision::AutoAllowed),
                (Mode::Agent, _) => (true, ToolDecision::NeedsApproval),
                _ => (false, ToolDecision::NotPermitted),
            };
            let case = format!("{mode:?} x {effect:?}");
            assert!(offered, "{case}");
            assert_eq!(decisions(&port), [want_decision], "{case}");
            let runs = want_decision != ToolDecision::NotPermitted;
            assert_eq!(probe.invocations(), usize::from(runs), "{case}");
            let approvals = usize::from(want_decision == ToolDecision::NeedsApproval);
            assert_eq!(approval_requests(&port), approvals, "{case}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn argv_prefix_rule_match_skips_approval_and_records_the_rule() {
    let policy = policy_with(
        Mode::Agent,
        &[(
            "run_command",
            Effect::RunProcess,
            Matcher::ArgvPrefix("cargo test"),
        )],
    );
    let rule = policy.rules().next().expect("rule").id;
    let argv = ["cargo", "test", "--workspace"].map(str::to_owned).to_vec();
    let runner = Arc::new(
        FakeTool::new(
            "run_command",
            process_effects(),
            Duration::from_secs(5),
            Behavior::Reply("passed"),
        )
        .with_subject(PolicySubject::from_argv(argv)),
    );
    let provider = FakeProvider::new(vec![tool_round("c1", "run_command"), text_round("ok")]);
    let port = FakePort::with_policy("hi", policy);
    let report = run_default(&provider, vec![runner.clone()], &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(decisions(&port), [ToolDecision::RuleAllowed(rule)]);
    assert_eq!(approval_requests(&port), 0);
    assert!(port.state.lock().expect("lock").approvals.is_empty());
    assert_eq!(runner.invocations(), 1);
}

/// The stored subject, decision and remember offers of one call under one rule.
async fn decide(
    effect: Effect,
    rule: Matcher,
    subject: PolicySubject,
) -> (ToolSubject, ToolDecision, Vec<(records::Matcher, String)>) {
    let (tool, effects) = match effect {
        Effect::RunProcess => ("run_command", process_effects()),
        _ => ("edit", write_effects()),
    };
    let fake = FakeTool::new(
        tool,
        effects,
        Duration::from_secs(5),
        Behavior::Reply("ran"),
    );
    let provider = FakeProvider::new(vec![tool_round("c1", tool), text_round("ok")]);
    let port = FakePort::with_policy("hi", policy_with(Mode::Agent, &[(tool, effect, rule)]));
    let fake = Arc::new(fake.with_subject(subject));
    run_default(&provider, vec![fake.clone()], &port).await;
    let mut stored = None;
    let mut offers = Vec::new();
    for fact in port.facts() {
        match fact {
            TurnFact::ToolCallRequested {
                origin: records::ToolOrigin::Script { .. },
                subject,
                decision,
                ..
            } => stored = Some((subject, decision)),
            TurnFact::ApprovalRequested {
                remember_scopes, ..
            } => offers.extend(
                remember_scopes
                    .iter()
                    .map(|scope| (scope.matcher, scope.pattern.as_str().to_owned())),
            ),
            _ => {}
        }
    }
    let (subject, decision) = stored.expect("one child");
    let runs = matches!(decision, ToolDecision::RuleAllowed(_));
    assert_eq!(fake.invocations(), usize::from(runs));
    (subject, decision, offers)
}

fn words(count: usize) -> Vec<String> {
    let start = ["cargo", "test"].map(str::to_owned);
    let rest = (2..count).map(|index| format!("w{index}"));
    start.into_iter().chain(rest).collect()
}

fn stored_words(subject: &ToolSubject) -> (Vec<&str>, u32) {
    let ToolSubject::Argv { words, omitted } = subject else {
        panic!("argv expected, got {subject:?}");
    };
    (words.iter().map(|word| word.as_str()).collect(), *omitted)
}

#[tokio::test(start_paused = true)]
async fn a_prefix_rule_still_matches_a_command_longer_than_its_stored_words() {
    let with = |extra: &[usize]| {
        let long = extra.iter().map(|bytes| "x".repeat(*bytes));
        words(2).into_iter().chain(long).collect::<Vec<_>>()
    };
    for (argv, kept) in [
        (words(8), 8),
        (words(9), 8),
        (words(500), 8),
        (with(&[128, 1]), 4),
        (with(&[129, 1]), 2),
        (with(&[1, 5_000]), 3),
    ] {
        let prefix = Matcher::ArgvPrefix("cargo test");
        let subject = PolicySubject::from_argv(argv.clone());
        let (stored, decision, _) = decide(Effect::RunProcess, prefix, subject).await;
        assert!(matches!(decision, ToolDecision::RuleAllowed(_)), "{argv:?}");
        let (words, omitted) = stored_words(&stored);
        assert_eq!(words, argv[..kept], "stored words are whole");
        assert_eq!(omitted as usize, argv.len() - kept);
    }
}

#[tokio::test(start_paused = true)]
async fn a_pattern_past_the_stored_words_asks_even_when_the_command_matches() {
    let cut = "x".repeat(128);
    let over = "x".repeat(129);
    let start = |word: &str| vec!["cargo".to_owned(), word.to_owned()];
    for (pattern, argv) in [
        (words(9).join(" "), words(9)),
        (words(9).join(" "), words(30)),
        (format!("cargo {over}"), start(&over)),
        // The start of a longer word is not that word.
        (format!("cargo {cut}"), start(&over)),
        (over.clone(), vec![over.clone()]),
    ] {
        let pattern: &'static str = pattern.leak();
        let subject = PolicySubject::from_argv(argv);
        let rule = Matcher::ArgvPrefix(pattern);
        let (_, decision, offers) = decide(Effect::RunProcess, rule, subject).await;
        assert_eq!(decision, ToolDecision::NeedsApproval, "{pattern}");
        let any = (records::Matcher::Any, String::new());
        let program = (records::Matcher::ArgvPrefix, "cargo".to_owned());
        let named = pattern.starts_with("cargo");
        assert_eq!(offers, if named { vec![any, program] } else { vec![any] });
    }
    let eight: &'static str = words(8).join(" ").leak();
    let subject = PolicySubject::from_argv(words(9));
    let rule = Matcher::ArgvPrefix(eight);
    let (_, decision, _) = decide(Effect::RunProcess, rule, subject).await;
    assert!(matches!(decision, ToolDecision::RuleAllowed(_)));
}

#[tokio::test(start_paused = true)]
async fn a_path_rule_needs_every_path_stored_whole() {
    let named = |bytes: usize| format!("src/{}", "a".repeat(bytes - 4));
    let few = |count: usize| (0..count).map(|index| format!("src/{index}")).collect();
    let mut outside: Vec<String> = few(4);
    outside.push("secret".to_owned());
    for (paths, kept, allowed) in [
        (few(4), 4, true),
        (few(5), 4, false),
        (outside, 4, false),
        (vec![named(512)], 1, true),
        (vec![named(513)], 0, false),
        (vec!["src/a".to_owned(), named(513)], 1, false),
    ] {
        let count = paths.len();
        let subject = PolicySubject::from_paths(paths);
        let rule = Matcher::PathGlob("src/**");
        let (stored, decision, offers) = decide(Effect::WriteWorkspace, rule, subject).await;
        assert_eq!(matches!(decision, ToolDecision::RuleAllowed(_)), allowed);
        let ToolSubject::Paths { paths, omitted } = stored else {
            panic!("paths expected, got {stored:?}");
        };
        assert_eq!((paths.len(), omitted as usize), (kept, count - kept));
        if !allowed {
            assert_eq!(decision, ToolDecision::NeedsApproval);
            assert_eq!(offers, [(records::Matcher::Any, String::new())]);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn an_opaque_command_is_shown_and_matches_no_prefix() {
    let shown = |command: String| async move {
        let subject = PolicySubject::from_opaque_command(command);
        let rule = Matcher::ArgvPrefix("cargo test");
        let (stored, decision, offers) = decide(Effect::RunProcess, rule, subject).await;
        assert_eq!(decision, ToolDecision::NeedsApproval);
        assert_eq!(offers, [(records::Matcher::Any, String::new())]);
        let ToolSubject::OpaqueCommand {
            text,
            omitted_bytes,
        } = stored
        else {
            panic!("command expected, got {stored:?}");
        };
        (text.as_str().to_owned(), omitted_bytes)
    };
    let line = "cargo test && rm -rf /";
    assert_eq!(shown(line.to_owned()).await, (line.to_owned(), 0));
    let exact = "x".repeat(512);
    assert_eq!(shown(exact.clone()).await, (exact.clone(), 0));
    assert_eq!(shown(format!("{exact}y")).await, (exact, 1));
    // A character across the bound is left out whole and counted.
    let wide = format!("{}\u{20ac};", "x".repeat(511));
    assert_eq!(shown(wide).await, ("x".repeat(511), 4));
}

#[tokio::test(start_paused = true)]
async fn argv_outside_the_rule_prefix_still_needs_approval() {
    let policy = policy_with(
        Mode::Agent,
        &[(
            "run_command",
            Effect::RunProcess,
            Matcher::ArgvPrefix("cargo test"),
        )],
    );
    let argv = ["rm", "-rf", "target"].map(str::to_owned).to_vec();
    let runner = Arc::new(
        FakeTool::new(
            "run_command",
            process_effects(),
            Duration::from_secs(5),
            Behavior::Reply("ran"),
        )
        .with_subject(PolicySubject::from_argv(argv)),
    );
    let provider = FakeProvider::new(vec![tool_round("c1", "run_command"), text_round("ok")]);
    let port = FakePort::with_policy("hi", policy);
    run_default(&provider, vec![runner.clone()], &port).await;
    assert_eq!(decisions(&port), [ToolDecision::NeedsApproval]);
    assert_eq!(completed_statuses(&port), [ToolStatus::Denied]);
    assert_eq!(runner.invocations(), 0);
}

#[tokio::test(start_paused = true)]
async fn path_glob_rule_matches_the_paths_the_tool_reports() {
    let policy = policy_with(
        Mode::Agent,
        &[("edit", Effect::WriteWorkspace, Matcher::PathGlob("src/**"))],
    );
    let editor = Arc::new(
        FakeTool::new(
            "edit",
            write_effects(),
            Duration::from_secs(5),
            Behavior::Reply("edited"),
        )
        .with_subject(PolicySubject::from_paths(vec!["src/lib.rs".to_owned()])),
    );
    let provider = FakeProvider::new(vec![tool_round("c1", "edit"), text_round("ok")]);
    let port = FakePort::with_policy("hi", policy);
    run_default(&provider, vec![editor.clone()], &port).await;
    assert!(matches!(
        decisions(&port)[..],
        [ToolDecision::RuleAllowed(_)]
    ));
    assert_eq!(editor.invocations(), 1);
}

#[tokio::test(start_paused = true)]
async fn opaque_arguments_match_only_any_rules() {
    let policy = policy_with(
        Mode::Agent,
        &[("edit", Effect::WriteWorkspace, Matcher::PathGlob("**"))],
    );
    let editor = tool("edit", write_effects(), Behavior::Reply("edited"));
    let provider = FakeProvider::new(vec![tool_round("c1", "edit"), text_round("ok")]);
    let port = FakePort::with_policy("hi", policy);
    run_default(&provider, vec![editor.clone()], &port).await;
    assert_eq!(decisions(&port), [ToolDecision::NeedsApproval]);
}

#[tokio::test(start_paused = true)]
async fn a_rule_remembered_on_approval_applies_to_the_next_call_of_the_round() {
    let runner = tool("run_command", process_effects(), Behavior::Reply("ran"));
    let mut steps = script_steps("c1", &[("run_command", "{}")]);
    steps.extend(script_steps("c2", &[("run_command", "{}")]));
    steps.push(finish(agent::FinishReason::ToolUse));
    let provider = FakeProvider::new(vec![steps, text_round("ok")]);
    let port = FakePort::new("hi");
    let remembered = policy_with(
        Mode::Agent,
        &[("run_command", Effect::RunProcess, Matcher::Any)],
    );
    port.edit(|state| {
        state.approval = Some((Duration::from_secs(1), ApprovalVerdict::Approved));
        state.remember = Some(remembered);
    });
    let report = run_default(&provider, vec![runner.clone()], &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    let decided = decisions(&port);
    assert_eq!(decided[0], ToolDecision::NeedsApproval);
    assert!(matches!(decided[1], ToolDecision::RuleAllowed(_)));
    assert_eq!(approval_requests(&port), 1);
    assert_eq!(runner.invocations(), 2);
}

#[tokio::test(start_paused = true)]
async fn approval_is_requested_durably_before_the_wait_and_start_follows_approval() {
    let writer = tool("write", write_effects(), Behavior::Reply("written"));
    let provider = FakeProvider::new(vec![tool_round("c1", "write"), text_round("ok")]);
    let port = FakePort::new("hi");
    port.edit(|state| state.approval = Some((Duration::from_secs(3), ApprovalVerdict::Approved)));
    run_default(&provider, vec![writer.clone()], &port).await;
    let kinds: Vec<&str> = port
        .facts()
        .iter()
        .filter_map(|fact| match fact {
            TurnFact::ToolCallRequested {
                origin: event_records::ToolOrigin::Script { .. },
                ..
            } => Some("requested"),
            TurnFact::ApprovalRequested { .. } => Some("approval"),
            TurnFact::ToolCallStarted {
                deadline_class: event_records::ToolDeadline::Native,
                ..
            } => Some("started"),
            TurnFact::ToolCallCompleted {
                child_digest: None, ..
            } => Some("completed"),
            TurnFact::RoundCompleted { .. } => Some("round_completed"),
            _ => None,
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "round_completed",
            "requested",
            "approval",
            "started",
            "completed",
            "round_completed"
        ]
    );
    let approval = port.facts().iter().find_map(|fact| match fact {
        TurnFact::ApprovalRequested { approval, .. } => Some(*approval),
        _ => None,
    });
    assert_eq!(
        port.state.lock().expect("lock").approvals,
        [approval.expect("approval")]
    );
    let phases: Vec<_> = port
        .deltas()
        .into_iter()
        .filter_map(|delta| match delta {
            TurnDelta::Phase { phase, .. } => Some(phase),
            _ => None,
        })
        .collect();
    assert!(phases.contains(&hn_code_turn_engine::TurnPhase::AwaitingApproval));
    assert_eq!(completed_statuses(&port), [ToolStatus::Ok]);
}

#[tokio::test(start_paused = true)]
async fn denied_call_is_never_invoked_and_the_model_reads_the_reason() {
    let writer = tool("write", write_effects(), Behavior::Reply("written"));
    let provider = FakeProvider::new(vec![tool_round("c1", "write"), text_round("ok")]);
    let port = FakePort::new("hi");
    port.edit(|state| {
        state.approval = Some((
            Duration::from_secs(2),
            ApprovalVerdict::Denied {
                reason: Some("not that file".to_owned()),
            },
        ))
    });
    let report = run_default(&provider, vec![writer.clone()], &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(completed_statuses(&port), [ToolStatus::Denied]);
    assert_eq!(writer.invocations(), 0);
    assert!(last_tool_result(&provider).contains("not that file"));
    assert!(port.state.lock().expect("lock").spools.is_empty());
}

#[tokio::test(start_paused = true)]
async fn approval_timeout_is_a_denial_and_the_turn_continues() {
    let writer = tool("write", write_effects(), Behavior::Reply("written"));
    let provider = FakeProvider::new(vec![tool_round("c1", "write"), text_round("ok")]);
    let port = FakePort::new("hi");
    port.edit(|state| state.approval = Some((Duration::from_secs(30), ApprovalVerdict::TimedOut)));
    let report = run_default(&provider, vec![writer.clone()], &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(completed_statuses(&port), [ToolStatus::ApprovalTimedOut]);
    assert_eq!(writer.invocations(), 0);
}

#[tokio::test(start_paused = true)]
async fn stop_during_the_approval_wait_returns_stopped_without_invoking() {
    let writer = tool("write", write_effects(), Behavior::Reply("written"));
    let provider = FakeProvider::new(vec![tool_round("c1", "write"), text_round("ok")]);
    let port = FakePort::new("hi");
    let forever = Duration::from_secs(10 * 24 * 3600);
    port.edit(|state| state.approval = Some((forever, ApprovalVerdict::Approved)));
    let cancel = CancellationToken::new();
    let started = Instant::now();
    let stopper = async {
        sleep(Duration::from_secs(4)).await;
        cancel.cancel();
    };
    let (report, ()) = tokio::join!(
        run(
            &provider,
            vec![writer.clone()],
            &port,
            spec(Mode::Agent, TurnConfig::default()),
            cancel.clone()
        ),
        stopper,
    );
    assert_eq!(started.elapsed(), Duration::from_secs(4));
    assert!(matches!(report.outcome, Outcome::Stopped { .. }));
    assert_eq!(writer.invocations(), 0);
    assert_eq!(approval_requests(&port), 1);
    assert!(!port.facts().iter().any(|fact| matches!(
        fact,
        TurnFact::ToolCallStarted {
            deadline_class: event_records::ToolDeadline::Native,
            ..
        }
    )));
    assert_eq!(provider.requests().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn cancelled_by_stop_verdict_ends_the_turn_as_stopped() {
    let writer = tool("write", write_effects(), Behavior::Reply("written"));
    let provider = FakeProvider::new(vec![tool_round("c1", "write"), text_round("ok")]);
    let port = FakePort::new("hi");
    port.edit(|state| state.approval = Some((Duration::ZERO, ApprovalVerdict::CancelledByStop)));
    let report = run_default(&provider, vec![writer.clone()], &port).await;
    assert!(matches!(report.outcome, Outcome::Stopped { .. }));
    assert_eq!(writer.invocations(), 0);
}

#[tokio::test(start_paused = true)]
async fn approval_wait_longer_than_budget_and_tool_deadline_does_not_expire_either() {
    let writer = tool("write", write_effects(), Behavior::Reply("written"));
    let provider = FakeProvider::new(vec![tool_round("c1", "write"), text_round("ok")]);
    let port = FakePort::new("hi");
    let wait = Duration::from_secs(3 * 3600);
    port.edit(|state| state.approval = Some((wait, ApprovalVerdict::Approved)));
    let config = config(|p| p.turn_active_budget = Duration::from_secs(60));
    let report = run(
        &provider,
        vec![writer.clone()],
        &port,
        spec(Mode::Agent, config),
        CancellationToken::new(),
    )
    .await;
    assert!(
        matches!(report.outcome, Outcome::Completed { .. }),
        "{report:?}"
    );
    assert_eq!(completed_statuses(&port), [ToolStatus::Ok]);
    assert_eq!(report.wall, wait);
    assert!(report.active < Duration::from_secs(1));
    assert_eq!(started_deadlines(&port), [Duration::from_secs(5)]);
}

#[tokio::test(start_paused = true)]
async fn an_answered_turn_stands_in_line_for_its_slot_without_spending_budget() {
    let verdicts = [
        (ApprovalVerdict::Approved, ToolStatus::Ok),
        (ApprovalVerdict::Denied { reason: None }, ToolStatus::Denied),
    ];
    for (verdict, status) in verdicts {
        let writer = tool("write", write_effects(), Behavior::Reply("written"));
        let provider = FakeProvider::new(vec![tool_round("c1", "write"), text_round("ok")]);
        let port = FakePort::new("hi");
        let line = Duration::from_secs(2 * 3600);
        port.edit(|state| {
            state.approval = Some((Duration::from_secs(1), verdict));
            state.slot_delay = line;
        });
        let config = config(|p| p.turn_active_budget = Duration::from_secs(60));
        let spec = spec(Mode::Agent, config);
        let report = run(
            &provider,
            vec![writer],
            &port,
            spec,
            CancellationToken::new(),
        )
        .await;
        assert!(
            matches!(report.outcome, Outcome::Completed { .. }),
            "{report:?}"
        );
        assert_eq!(completed_statuses(&port), [status]);
        assert_eq!(report.wall, line + Duration::from_secs(1));
        assert!(report.active < Duration::from_secs(1), "{report:?}");
        let state = port.state.lock().expect("lock");
        assert_eq!((state.slot_returns, state.slot_free), (1, false));
    }
}

#[tokio::test(start_paused = true)]
async fn a_stop_while_the_turn_stands_in_line_ends_it_at_once() {
    let writer = tool("write", write_effects(), Behavior::Reply("written"));
    let provider = FakeProvider::new(vec![tool_round("c1", "write"), text_round("ok")]);
    let port = FakePort::new("hi");
    port.edit(|state| {
        state.approval = Some((Duration::from_secs(1), ApprovalVerdict::Approved));
        state.slot_delay = Duration::from_secs(3600);
    });
    let token = CancellationToken::new();
    let spec = spec(Mode::Agent, config(|_| {}));
    let turn = run(&provider, vec![writer.clone()], &port, spec, token.clone());
    let (report, ()) = tokio::join!(turn, async {
        tokio::time::sleep(Duration::from_secs(5)).await;
        token.cancel();
    });
    assert!(
        matches!(report.outcome, Outcome::Stopped { .. }),
        "{report:?}"
    );
    assert_eq!(report.wall, Duration::from_secs(5));
    assert_eq!(writer.invocations(), 0);
    assert_eq!(completed_statuses(&port), [ToolStatus::Cancelled]);
}

#[tokio::test(start_paused = true)]
async fn tool_that_honours_its_deadline_reports_timed_out_with_possible_effects() {
    let runner = tool("run_command", process_effects(), Behavior::HonourDeadline);
    let reader = tool("read", read_effects(), Behavior::HonourDeadline);
    let mut steps = script_steps("c1", &[("run_command", "{}")]);
    steps.extend(script_steps("c2", &[("read", "{}")]));
    steps.push(finish(agent::FinishReason::ToolUse));
    let provider = FakeProvider::new(vec![steps, text_round("ok")]);
    let port = FakePort::new("hi");
    port.edit(|state| state.approval = Some((Duration::ZERO, ApprovalVerdict::Approved)));
    let report = run_default(&provider, vec![runner, reader], &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(
        completed_statuses(&port),
        [ToolStatus::TimedOut, ToolStatus::TimedOut]
    );
    assert_eq!(partial_effects(&port), [Effects::Possible, Effects::None]);
}

#[tokio::test(start_paused = true)]
async fn hard_deadline_expiry_of_an_effectful_tool_is_timed_out_and_possibly_effectful() {
    let runner = tool("run_command", process_effects(), Behavior::Hang);
    let provider = FakeProvider::new(vec![tool_round("c1", "run_command"), text_round("ok")]);
    let port = FakePort::new("hi");
    port.edit(|state| state.approval = Some((Duration::ZERO, ApprovalVerdict::Approved)));
    let report = run_default(&provider, vec![runner], &port).await;
    assert!(matches!(report.outcome, Outcome::Failed { .. }));
    assert!(report.drain_timed_out);
    assert!(completed_statuses(&port).is_empty());
}

#[tokio::test(start_paused = true)]
async fn requested_timeout_above_the_default_is_honoured_up_to_the_tool_max() {
    let runner = Arc::new(FakeTool::with_max(
        "run_command",
        read_effects(),
        Duration::from_secs(5),
        Duration::from_secs(60),
        Behavior::HonourDeadline,
    ));
    let mut steps = script_steps("c1", &[("run_command", "{\"timeout_secs\":20}")]);
    steps.extend(script_steps(
        "c2",
        &[("run_command", "{\"timeout_secs\":600}")],
    ));
    steps.push(finish(agent::FinishReason::ToolUse));
    let provider = FakeProvider::new(vec![steps, text_round("ok")]);
    let port = FakePort::new("hi");
    let started = Instant::now();
    let report = run_default(&provider, vec![runner.clone()], &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    let want = [Duration::from_secs(20), Duration::from_secs(60)];
    assert_eq!(started_deadlines(&port), want);
    for (seen, want) in runner.deadlines.lock().expect("lock").iter().zip(want) {
        assert!(
            want.saturating_sub(*seen) < Duration::from_secs(1),
            "{seen:?} vs {want:?}"
        );
    }
    // The tool honoured each deadline, so the turn took their sum, not two defaults.
    let elapsed = started.elapsed();
    assert!(elapsed > Duration::from_secs(79) && elapsed <= Duration::from_secs(80));
}

#[tokio::test(start_paused = true)]
async fn requested_timeout_is_capped_by_tool_deadline_max() {
    let runner = Arc::new(FakeTool::with_max(
        "run_command",
        read_effects(),
        Duration::from_secs(5),
        Duration::from_secs(60),
        Behavior::Reply("ok"),
    ));
    let mut steps = script_steps("c1", &[("run_command", "{\"timeout_secs\":50}")]);
    steps.push(finish(agent::FinishReason::ToolUse));
    let provider = FakeProvider::new(vec![steps, text_round("ok")]);
    let port = FakePort::new("hi");
    let config = config(|p| p.tool_deadline_max = Duration::from_secs(30));
    run(
        &provider,
        vec![runner],
        &port,
        spec(Mode::Agent, config),
        CancellationToken::new(),
    )
    .await;
    assert_eq!(started_deadlines(&port), [Duration::from_secs(30)]);
}

#[tokio::test(start_paused = true)]
async fn budget_expiry_dropping_an_effectful_tool_reports_it_open_and_possibly_effectful() {
    let runner = Arc::new(FakeTool::new(
        "run_command",
        process_effects(),
        Duration::from_secs(600),
        Behavior::Hang,
    ));
    let provider = FakeProvider::new(vec![tool_round("c1", "run_command")]);
    let port = FakePort::new("hi");
    port.edit(|state| state.approval = Some((Duration::ZERO, ApprovalVerdict::Approved)));
    let config = config(|p| p.turn_active_budget = Duration::from_secs(30));
    let report = run(
        &provider,
        vec![runner],
        &port,
        spec(Mode::Agent, config),
        CancellationToken::new(),
    )
    .await;
    assert_eq!(class(&report), FailureClass::TurnBudgetExceeded);
    assert!(report.drain_timed_out);
}

#[tokio::test(start_paused = true)]
async fn each_started_call_gets_its_own_spool_and_writes_to_it() {
    let emitter = tool(
        "emit",
        read_effects(),
        Behavior::Emit(vec![b"out".to_vec()]),
    );
    let mut steps = script_steps("c1", &[("emit", "{}")]);
    steps.extend(script_steps("c2", &[("emit", "{}")]));
    steps.push(finish(agent::FinishReason::ToolUse));
    let provider = FakeProvider::new(vec![steps, text_round("ok")]);
    let port = FakePort::new("hi");
    run_default(&provider, vec![emitter], &port).await;
    let state = port.state.lock().expect("lock");
    assert_eq!(state.spools.len(), 2);
    assert_ne!(state.spools[0].0, state.spools[1].0);
    for (_, spool) in &state.spools {
        assert_eq!(*spool.bytes.lock().expect("spool"), b"out");
    }
}

#[tokio::test(start_paused = true)]
async fn spool_failure_fails_the_turn_without_invoking_the_tool() {
    let reader = tool("read", read_effects(), Behavior::Reply("body"));
    let provider = FakeProvider::new(vec![tool_round("c1", "read"), text_round("ok")]);
    let port = FakePort::new("hi");
    port.edit(|state| state.fail_spool = true);
    let report = run_default(&provider, vec![reader.clone()], &port).await;
    assert_eq!(class(&report), FailureClass::Internal);
    assert_eq!(reader.invocations(), 0);
    assert_eq!(completed_statuses(&port), [ToolStatus::Error]);
}

fn emit_and_collect(chunks: Vec<Vec<u8>>) -> (Vec<u8>, Vec<(u64, Vec<u8>)>) {
    let input: Vec<u8> = chunks.concat();
    let emitter = tool("emit", read_effects(), Behavior::Emit(chunks));
    let provider = FakeProvider::new(vec![tool_round("c1", "emit"), text_round("ok")]);
    let port = FakePort::new("hi");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .expect("runtime");
    runtime.block_on(run_default(&provider, vec![emitter], &port));
    let deltas = output_deltas(&port)
        .into_iter()
        .filter(|(_, data)| data != b"working")
        .collect();
    (input, deltas)
}

fn assert_contiguous(input: &[u8], deltas: &[(u64, Vec<u8>)]) {
    let mut joined = b"working".to_vec();
    let mut offset = joined.len() as u64;
    for (at, data) in deltas {
        assert!(data.len() <= MAX_DELTA_BYTES, "{} bytes", data.len());
        assert!(!data.is_empty());
        assert_eq!(*at, offset);
        offset += data.len() as u64;
        joined.extend_from_slice(data);
    }
    assert_eq!(&joined[b"working".len()..], input);
}

#[test]
fn large_output_is_chunked_within_the_delta_bound_with_contiguous_offsets() {
    let (input, deltas) = emit_and_collect(vec![vec![b'a'; 3 * MAX_DELTA_BYTES + 17]]);
    assert_contiguous(&input, &deltas);
    assert_eq!(deltas.len(), 4);
}

#[test]
fn multibyte_output_chunks_never_end_inside_a_character() {
    let text = "€".repeat(MAX_DELTA_BYTES);
    let (input, deltas) = emit_and_collect(vec![text.into_bytes()]);
    assert_contiguous(&input, &deltas);
    for (_, data) in &deltas {
        std::str::from_utf8(data).expect("whole characters");
    }
}

#[test]
fn a_character_split_across_reads_is_held_until_it_completes() {
    let euro = "€".as_bytes().to_vec();
    let chunks = vec![
        [b"ab".as_slice(), &euro[..1]].concat(),
        euro[1..2].to_vec(),
        [&euro[2..], b"cd".as_slice()].concat(),
    ];
    let (input, deltas) = emit_and_collect(chunks);
    assert_contiguous(&input, &deltas);
    for (_, data) in &deltas {
        std::str::from_utf8(data).expect("whole characters");
    }
}

#[test]
fn an_unfinished_character_at_the_end_is_flushed_when_the_tool_returns() {
    let euro = "€".as_bytes().to_vec();
    let (input, deltas) = emit_and_collect(vec![[b"tail".as_slice(), &euro[..2]].concat()]);
    assert_contiguous(&input, &deltas);
}

#[test]
fn invalid_utf8_output_passes_through_within_the_bound() {
    let (input, deltas) = emit_and_collect(vec![vec![0xFF; 2 * MAX_DELTA_BYTES + 3]]);
    assert_contiguous(&input, &deltas);
}

#[tokio::test(start_paused = true)]
async fn long_text_and_argument_fragments_are_split_into_bounded_deltas() {
    let long = "ü".repeat(MAX_DELTA_BYTES);
    let mut steps = vec![start(0), delta(0, &long)];
    steps.extend(tool_steps("c1", "read", &format!("\"{long}\"")));
    steps.push(finish(agent::FinishReason::ToolUse));
    let reader = tool("read", read_effects(), Behavior::Reply("body"));
    let provider = FakeProvider::new(vec![steps, text_round("ok")]);
    let port = FakePort::new("hi");
    run_default(&provider, vec![reader], &port).await;
    let (mut text, mut args) = (String::new(), String::new());
    for delta in port.deltas() {
        match delta {
            TurnDelta::Block { text: piece, .. } => {
                assert!(piece.len() <= MAX_DELTA_BYTES);
                text.push_str(&piece);
            }
            TurnDelta::ToolArgs { json, .. } => {
                assert!(json.len() <= MAX_DELTA_BYTES);
                args.push_str(&json);
            }
            _ => {}
        }
    }
    // The second round adds its own "ok" block.
    assert_eq!(text, format!("{long}ok"));
    assert_eq!(args, format!("\"{long}\""));
}

#[tokio::test(start_paused = true)]
async fn concurrent_children_pause_the_budget_for_the_union_of_approval_waits() {
    let writer = tool("write", write_effects(), Behavior::Reply("written"));
    let mut steps = script_steps("parent", &[("write", "{}"), ("write", "{}")]);
    steps.push(finish(agent::FinishReason::ToolUse));
    let provider = FakeProvider::new(vec![steps, text_round("done")]);
    let port = FakePort::new("hi");
    port.edit(|state| state.approval = Some((Duration::from_secs(60), ApprovalVerdict::Approved)));
    let config = config(|parts| parts.turn_active_budget = Duration::from_secs(1));
    let report = run(
        &provider,
        vec![writer.clone()],
        &port,
        spec(Mode::Agent, config),
        CancellationToken::new(),
    )
    .await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(writer.invocations(), 2);
    assert_eq!(approval_requests(&port), 2);
    assert_eq!(
        report
            .wall
            .checked_sub(report.active)
            .expect("wall includes active"),
        Duration::from_secs(60)
    );
    let facts = port.facts();
    let second_approval = facts
        .iter()
        .enumerate()
        .filter(|(_, fact)| matches!(fact, TurnFact::ApprovalRequested { .. }))
        .nth(1)
        .expect("second approval")
        .0;
    let first_start = facts
        .iter()
        .position(|fact| {
            matches!(
                fact,
                TurnFact::ToolCallStarted {
                    deadline_class: event_records::ToolDeadline::Native,
                    ..
                }
            )
        })
        .expect("child starts");
    assert!(second_approval < first_start);
}

#[tokio::test(start_paused = true)]
async fn denied_child_discards_the_remaining_model_intents_and_pairs_only_the_prefix() {
    let writer = tool("write", write_effects(), Behavior::Reply("written"));
    let reader = tool("read", read_effects(), Behavior::Reply("read"));
    let mut steps = script_steps("parent", &[("write", "{}")]);
    steps.extend(script_steps("omitted", &[("read", "{}")]));
    steps.push(finish(agent::FinishReason::ToolUse));
    let provider = FakeProvider::new(vec![steps, text_round("done")]);
    let port = FakePort::new("hi");
    let report = run_default(&provider, vec![writer.clone(), reader.clone()], &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(writer.invocations(), 0);
    assert_eq!(reader.invocations(), 0);
    let facts = port.facts();
    assert!(facts.iter().any(|fact| matches!(fact, TurnFact::RoundAdmissionClosed { round: 1, admission } if admission.admitted == 1 && admission.cutoff == Some(event_records::RoundCutoff::PermissionDenied))));
    let requests = provider.requests();
    let assistant = requests[1]
        .messages()
        .iter()
        .find_map(|message| match message {
            agent::ChatMessage::Assistant { tool_calls, .. } => Some(tool_calls),
            _ => None,
        })
        .expect("assistant calls");
    assert_eq!(assistant.len(), 1);
    assert_eq!(assistant[0].id().as_str(), "parent");
    assert!(requests[1].messages().iter().any(
        |message| matches!(message, agent::ChatMessage::User { text } if text.contains("never ran"))
    ));
}

#[tokio::test(start_paused = true)]
async fn two_concurrent_children_close_before_the_parent() {
    let reader = tool("read", read_effects(), Behavior::Reply("read"));
    let mut steps = script_steps("parent", &[("read", "{}"), ("read", "{}")]);
    steps.push(finish(agent::FinishReason::ToolUse));
    let provider = FakeProvider::new(vec![steps, text_round("done")]);
    let port = FakePort::new("hi");
    let report = run_default(&provider, vec![reader.clone()], &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(reader.invocations(), 2);
    let facts = port.facts();
    let children: Vec<_> = facts
        .iter()
        .filter_map(|fact| match fact {
            TurnFact::ToolCallRequested {
                tool_call,
                origin:
                    event_records::ToolOrigin::Script {
                        parent, ordinal, ..
                    },
                ..
            } => Some((*tool_call, *parent, *ordinal)),
            _ => None,
        })
        .collect();
    assert_eq!(children.len(), 2);
    assert_eq!(children[0].1, children[1].1);
    assert_eq!([children[0].2, children[1].2], [0, 1]);
    let parent_end = facts.iter().position(|fact| matches!(fact, TurnFact::ToolCallCompleted { tool_call, .. } if *tool_call == children[0].1)).expect("parent completed");
    for (child, _, _) in children {
        let closure = facts.iter().position(|fact| matches!(fact, TurnFact::ToolCallCompleted { tool_call, .. } if *tool_call == child)).expect("child completed");
        assert!(closure < parent_end);
    }
}

#[tokio::test(start_paused = true)]
async fn a_scripts_short_description_is_carried_in_its_subject() {
    let args = r#"{"code":"print(1)","short_description":"Prints one line"}"#;
    let mut steps = tool_steps("parent", "run_script", args);
    steps.push(finish(agent::FinishReason::ToolUse));
    let provider = FakeProvider::new(vec![steps, text_round("done")]);
    let port = FakePort::new("hi");
    let report = run_default(&provider, Vec::new(), &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    let facts = port.facts();
    let subject = facts
        .iter()
        .find_map(|fact| match fact {
            TurnFact::ToolCallRequested { subject, .. } => Some(subject),
            _ => None,
        })
        .expect("a request");
    let records::ToolSubject::Delegated { short_description } = subject else {
        panic!("delegated expected, got {subject:?}");
    };
    assert_eq!(short_description.as_str(), "Prints one line");
}

#[tokio::test(start_paused = true)]
async fn malformed_script_envelopes_never_start_and_replay_safe_placeholders() {
    for args in [
        r#"{"code":"print(1)","code":"print(2)"}"#,
        r#"{"code":"print(1)","other":true}"#,
        r##"{"code":"# options: {\"timeout_ms\":null}\nprint(1)"}"##,
        r##"{"code":"# options: {\"max_output_bytes\":0}\nprint(1)"}"##,
        r##"{"code":"# options: {\"timeout_ms\":1}\n# options: {}\nprint(1)"}"##,
        r#"{"code":"```python\nprint(1)\n```"}"#,
    ] {
        let mut steps = tool_steps("parent", "run_script", args);
        steps.push(finish(agent::FinishReason::ToolUse));
        let provider = FakeProvider::new(vec![steps, text_round("done")]);
        let port = FakePort::new("hi");
        let report = run_default(&provider, Vec::new(), &port).await;
        assert!(
            matches!(report.outcome, Outcome::Completed { .. }),
            "{args}"
        );
        assert_eq!(completed_statuses(&port), [ToolStatus::Error]);
        assert!(
            !port
                .facts()
                .iter()
                .any(|fact| matches!(fact, TurnFact::ToolCallStarted { .. }))
        );
        let second = &provider.requests()[1];
        let call = second
            .messages()
            .iter()
            .find_map(|message| match message {
                agent::ChatMessage::Assistant { tool_calls, .. } => tool_calls.first(),
                _ => None,
            })
            .expect("paired assistant call");
        let json: serde_json::Value =
            serde_json::from_str(call.arguments().as_str()).expect("valid replay JSON");
        assert_eq!(
            json.get("code").and_then(serde_json::Value::as_str),
            Some("# refused invocation omitted")
        );
    }
}

#[tokio::test(start_paused = true)]
async fn deferred_effect_metadata_is_kept_with_the_parent_digest() {
    let mut steps = tool_steps("parent", "run_script", r#"{"code":"report"}"#);
    steps.push(finish(agent::FinishReason::ToolUse));
    let provider = FakeProvider::new(vec![steps, text_round("done")]);
    let port = FakePort::new("hi");
    let report = run_default(&provider, Vec::new(), &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    let digest = port
        .facts()
        .into_iter()
        .find_map(|fact| match fact {
            TurnFact::ToolCallCompleted {
                child_digest: Some(digest),
                ..
            } => Some(digest),
            _ => None,
        })
        .expect("parent digest");
    assert_eq!(digest.total, 0);
    assert_eq!(digest.unreleased_effects, 1);
    assert_eq!(
        digest
            .unreleased_first_names
            .iter()
            .next()
            .expect("name")
            .as_str(),
        "write"
    );
}

#[tokio::test(start_paused = true)]
async fn missing_adapter_report_counts_unobserved_ticket_outcomes() {
    let reader = tool("read", read_effects(), Behavior::HonourCancel);
    let args = serde_json::json!({"code": "abandon:[[\"read\",\"{}\"]]"}).to_string();
    let mut steps = tool_steps("parent", "run_script", &args);
    steps.push(finish(agent::FinishReason::ToolUse));
    let provider = FakeProvider::new(vec![steps, text_round("done")]);
    let port = FakePort::new("hi");
    let report = run_default(&provider, vec![reader], &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    let digest = port
        .facts()
        .into_iter()
        .find_map(|fact| match fact {
            TurnFact::ToolCallCompleted {
                child_digest: Some(digest),
                ..
            } => Some(digest),
            _ => None,
        })
        .expect("parent digest");
    assert_eq!(digest.total, 1);
    assert_eq!(digest.undelivered, 1);
    assert_eq!(digest.unconsumed_reads, 1);
}
