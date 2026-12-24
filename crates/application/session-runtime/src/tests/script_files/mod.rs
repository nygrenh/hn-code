//! Scripts' files together with their calls: approvals, rules, modes, counts and restarts.
#![cfg(unix)]
use crate::prelude::*;

use std::{fs, sync::Arc, sync::atomic::Ordering};

use agent::Tool;
use serde_json::{Value, json};
use session::{
    ApprovalRequested, SessionEvent, ToolCallRequested, ToolDecision, re_exports::ToolStatus,
};
use tokio::time::timeout;
use tools_workspace::{EditTool, ReadFileTool, RunCommandTool, WriteTool};
use work_queue::{
    AllowMatcher, AllowRuleSpec, AllowRuleTool, Effect as RuleEffect, ItemState, Mode,
    PolicyRuleChange, ProfileChoice, RulePattern, SetPolicy, TimeoutChoice, TurnPayload,
};

use super::{
    approval::{approve, pending_approval},
    branches::{try_submit, turn_lane},
    fixtures::{
        Harness, WAIT, config, device, enqueue, finished, script_round, text_round, wait_events,
    },
};
use crate::{ActorConfigParts, SessionHandle};

/// One turn whose rounds run `scripts`, with the real workspace tools.
async fn harness(scripts: Vec<Value>, change: impl FnOnce(&mut ActorConfigParts)) -> Harness {
    let mut rounds: Vec<_> = scripts
        .into_iter()
        .enumerate()
        .map(|(index, code)| script_round(&format!("c{index}"), code))
        .collect();
    rounds.push(text_round("done"));
    let mut harness = Harness::new(rounds, config(change)).await;
    let tools: Vec<Arc<dyn Tool>> = vec![
        Arc::new(ReadFileTool::try_new().expect("tool")),
        Arc::new(EditTool::try_new().expect("tool")),
        Arc::new(WriteTool::try_new().expect("tool")),
        Arc::new(RunCommandTool::try_new().expect("tool")),
    ];
    harness.with_tools(tools);
    fs::create_dir_all(harness.folder()).expect("project");
    harness
}

async fn set(harness: &Harness, handle: &SessionHandle, mode: Option<Mode>, rules: &[RuleOf]) {
    let rules = rules.iter().map(|(effect, matcher)| {
        PolicyRuleChange::Add(AllowRuleSpec {
            tool: AllowRuleTool::new("*").expect("tool"),
            effect: *effect,
            matcher: matcher.clone(),
            environment: None,
        })
    });
    let policy = SetPolicy::new(
        mode,
        ProfileChoice::Keep,
        TimeoutChoice::Keep,
        rules.collect(),
    );
    let policy = TurnPayload::SetPolicy(policy.expect("policy"));
    let item = try_submit(handle, turn_lane(policy))
        .await
        .expect("enqueued");
    harness.wait_item(item, ItemState::is_terminal).await;
}

type RuleOf = (RuleEffect, AllowMatcher);

fn all_writes() -> RuleOf {
    (RuleEffect::WriteWorkspace, AllowMatcher::Any)
}

async fn turn_end(handle: &SessionHandle) -> Vec<SessionEvent> {
    wait_events(handle, |events| !finished(events).is_empty()).await
}

fn children(events: &[SessionEvent]) -> Vec<&ToolCallRequested> {
    let requests = events.iter().filter_map(|event| match event {
        SessionEvent::ToolCallRequested(request) => Some(&**request),
        _ => None,
    });
    requests
        .filter(|request| request.origin.parent().is_some())
        .collect()
}

/// How each script ended, with its error text.
fn scripts(events: &[SessionEvent]) -> Vec<(ToolStatus, session::re_exports::ChildDigest)> {
    let ended = events.iter().filter_map(|event| match event {
        SessionEvent::ToolCallCompleted(done) => Some((done.status, done.child_digest.clone()?)),
        _ => None,
    });
    ended.collect()
}

fn approvals(events: &[SessionEvent]) -> Vec<&ApprovalRequested> {
    let requests = events.iter().filter_map(|event| match event {
        SessionEvent::ApprovalRequested(request) => Some(&**request),
        _ => None,
    });
    requests.collect()
}

fn write(path: &str, content: &str) -> Value {
    let args = json!({ "path": path, "content": content }).to_string();
    json!(["write", args])
}

fn command(line: &str, cwd: Option<&str>) -> Value {
    let mut args = json!({ "command": line });
    if let Some(cwd) = cwd {
        args["cwd"] = json!(cwd);
    }
    json!(["run_command", args.to_string()])
}

#[tokio::test(flavor = "multi_thread")]
async fn file_work_leaves_counts_and_no_events_and_scratch_survives_a_restart() {
    let first = json!({ "files": [
        ["read", "a.txt", "text"],
        ["write", "SCRATCH/kept/x", "12345"],
        ["read", "SCRATCH/kept/x", "12345"],
        ["unread", "SCRATCH/no", "does not exist"],
    ]});
    let mut harness = harness(vec![first], |_| {}).await;
    fs::write(harness.folder().join("a.txt"), "text").expect("file");
    let (handle, _exit) = harness.start().await;
    enqueue(&handle, "go").await;
    let events = turn_end(&handle).await;
    assert!(children(&events).is_empty(), "file work is no call");
    let ended = scripts(&events);
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].0, ToolStatus::Ok);
    let files = &ended[0].1.files;
    assert_eq!((files.files_read, files.bytes_read), (2, 9));
    assert_eq!((files.scratch_writes, files.scratch_bytes), (1, 5));
    harness.crash().await;
    let again = json!({ "files": [["read", "SCRATCH/kept/x", "12345"]] });
    harness.provider.push(script_round("again", again));
    harness.provider.push(text_round("done"));
    let (handle, _exit) = harness.start().await;
    enqueue(&handle, "again").await;
    let events = wait_events(&handle, |events| finished(events).len() == 2).await;
    assert!(
        scripts(&events)
            .iter()
            .all(|(status, _)| *status == ToolStatus::Ok)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn scratch_changes_in_plan_mode_and_not_in_ask_mode() {
    let refused = "files, also those in SCRATCH, cannot be changed in \"Answer questions\" mode.";
    for (mode, step) in [
        (Mode::Ask, ["unwritten", "SCRATCH/x", refused]),
        (Mode::Plan, ["write", "SCRATCH/x", "draft"]),
    ] {
        let steps = json!({ "files": [step, ["read", "SCRATCH/kept", "kept"]] });
        let mut harness = harness(vec![steps], |_| {}).await;
        fs::create_dir(harness.scratch()).expect("scratch");
        fs::write(harness.scratch().join("kept"), "kept").expect("file");
        let (handle, _exit) = harness.start().await;
        set(&harness, &handle, Some(mode), &[]).await;
        enqueue(&handle, "go").await;
        let events = turn_end(&handle).await;
        assert_eq!(scripts(&events)[0].0, ToolStatus::Ok, "{mode:?}");
        assert_eq!(harness.scratch().join("x").exists(), mode == Mode::Plan);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_approval_shows_the_change_and_covers_only_the_file_it_showed() {
    let script = json!({ "calls": [write("a.txt", "one\nTWO\n")] });
    for changes in [false, true] {
        let mut harness = harness(vec![script.clone()], |_| {}).await;
        let file = harness.folder().join("a.txt");
        fs::write(&file, "one\ntwo\n").expect("file");
        let (handle, _exit) = harness.start().await;
        enqueue(&handle, "go").await;
        let approval = pending_approval(&handle).await;
        if changes {
            fs::write(&file, "theirs\n").expect("change");
        }
        timeout(WAIT, handle.respond_approval(approve(approval, device())))
            .await
            .expect("in time")
            .expect("answer");
        let events = turn_end(&handle).await;
        let asked = approvals(&events);
        let diff = asked[0].proposed_diff.as_ref().expect("a real diff");
        assert_eq!((diff.insertions, diff.deletions), (1, 1));
        assert!(asked[0].args_preview.as_str().contains(r#""base":""#));
        let (status, want) = if changes {
            (ToolStatus::Error, "theirs\n")
        } else {
            (ToolStatus::Ok, "one\nTWO\n")
        };
        assert_eq!(scripts(&events)[0].0, status);
        assert_eq!(fs::read_to_string(&file).expect("text"), want);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_script_writes_only_over_what_it_read_last() {
    let read = |text: &str| json!(["read", "a.txt", text]);
    let edit = json!({ "path": "a.txt", "old": "one", "new": "two" }).to_string();
    let edit = json!(["edit", edit]);
    let fresh = json!({
        "files": [read("one\n")],
        "calls": [edit, write("a.txt", "three\n"), write("a.txt", "four\n")],
        "batch": 1,
    });
    // Another script has read nothing, so it is not held to what the first one saw.
    let other = json!({ "calls": [write("a.txt", "five\n")] });
    let mut harness = harness(vec![fresh, other], |_| {}).await;
    let file = harness.folder().join("a.txt");
    fs::write(&file, "one\n").expect("file");
    let (handle, _exit) = harness.start().await;
    set(&harness, &handle, None, &[all_writes()]).await;
    enqueue(&handle, "go").await;
    let events = turn_end(&handle).await;
    assert!(
        scripts(&events)
            .iter()
            .all(|(status, _)| *status == ToolStatus::Ok)
    );
    assert_eq!(fs::read_to_string(&file).expect("text"), "five\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn hidden_arguments_of_the_model_are_refused_before_anything_is_recorded() {
    for (tool, args) in [
        (
            "write",
            json!({ "path": "a", "content": "x", "base": null }),
        ),
        (
            "run_command",
            json!({ "command": "ls", "uses_scratch": false }),
        ),
    ] {
        let script = json!({ "calls": [[tool, args.to_string()]] });
        let mut harness = harness(vec![script], |_| {}).await;
        let (handle, _exit) = harness.start().await;
        enqueue(&handle, "go").await;
        let events = turn_end(&handle).await;
        assert!(children(&events).is_empty(), "{tool}");
        assert_ne!(scripts(&events)[0].0, ToolStatus::Ok, "{tool}");
        assert!(!harness.folder().join("a").exists());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rule_for_a_program_never_covers_scratch_and_all_commands_does() {
    let prefix = AllowMatcher::ArgvPrefix(RulePattern::new("python3").expect("pattern"));
    let process = RuleEffect::RunProcess;
    for (matcher, scratch_asks) in [(prefix, true), (AllowMatcher::Any, false)] {
        let mut harness = harness(Vec::new(), |_| {}).await;
        harness.provider.clear();
        fs::write(harness.folder().join("tool.py"), "").expect("file");
        fs::create_dir(harness.scratch()).expect("scratch");
        let link = harness.folder().join("link");
        std::os::unix::fs::symlink(harness.scratch(), link).expect("link");
        let scratch = harness.scratch().display().to_string();
        for (index, call) in [
            command("python3 tool.py", None),
            command(&format!("python3 {scratch}/x.py"), None),
            command("python3 ../session/scratch/x.py", None),
            command(&format!("python3 tool.py --opt={scratch}/x.py"), None),
            command("python3 link/x.py", None),
            command("python3 x.py", Some(&scratch)),
            command("python3 $HN_CODE_SCRATCH/x.py", None),
        ]
        .into_iter()
        .enumerate()
        {
            harness
                .provider
                .push(script_round(&format!("c{index}"), call));
            harness.provider.push(text_round("done"));
        }
        let (handle, _exit) = harness.start().await;
        set(&harness, &handle, None, &[(process, matcher)]).await;
        for turn in 0..7 {
            enqueue(&handle, "go").await;
            let asks = turn > 0 && scratch_asks;
            let events = wait_events(&handle, |events| {
                finished(events).len() > turn || approvals(events).len() == turn && asks
            })
            .await;
            let call = children(&events)[turn].clone();
            let allowed = matches!(call.decision, ToolDecision::RuleAllowed(_));
            assert_eq!(allowed, !asks, "{:?}", call.subject);
            if asks {
                let request = approvals(&events)[turn - 1].clone();
                let offered = request.remember_scopes.as_slice();
                assert!(offered.iter().all(|scope| scope.pattern.is_empty()));
                let yes = approve(request.approval_id, device());
                let answered = timeout(WAIT, handle.respond_approval(yes)).await;
                answered.expect("in time").expect("answer");
                wait_events(&handle, |events| finished(events).len() > turn).await;
            }
        }
        assert_eq!(harness.executor.calls.load(Ordering::SeqCst), 7);
        let ran = harness.executor.environment.lock().expect("lock").clone();
        let ran = ran.expect("environment");
        let told = ran.explicit().find(|(name, _)| *name == "HN_CODE_SCRATCH");
        assert_eq!(told.expect("set").1, scratch.as_str());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_full_scratch_refuses_scripts_while_the_session_goes_on() {
    let full = "SCRATCH is full (8 bytes)";
    let script = json!({ "files": [
        ["write", "SCRATCH/a", "12345678"],
        ["unwritten", "SCRATCH/b", full],
    ], "calls": [write("a.txt", "project\n")] });
    let low = json!({ "files": [["unwritten", "SCRATCH/b", full]] });
    let mut harness = harness(vec![script, low], |parts| {
        parts.script_files.scratch_bytes = 8;
    })
    .await;
    let (handle, _exit) = harness.start().await;
    set(&harness, &handle, None, &[all_writes()]).await;
    enqueue(&handle, "go").await;
    let events = turn_end(&handle).await;
    assert_eq!(scripts(&events).len(), 2);
    assert!(
        scripts(&events)
            .iter()
            .all(|(status, _)| *status == ToolStatus::Ok)
    );
    let written = fs::read_to_string(harness.folder().join("a.txt"));
    assert_eq!(written.expect("text"), "project\n");
}
