//! What requests over a real session have in common.
use crate::prelude::*;

use agent::{ChatMessage, Effect, ModelEvent, ReplayFormat, ReplayState, ToolStatus as Ended};
use serde_json::json;
use session::{SessionEvent, re_exports::Mode};
use work_queue::{
    ItemState, ProfileChoice, SetPolicy, StateKind, StopScope, TimeoutChoice, TurnPayload,
};

use super::{
    branches::{try_submit, turn_lane},
    children::tool,
    fixtures::{
        Act, Command, Harness, Step, config, enqueue, script_round, text_round, wait_calls,
        wait_events,
    },
    stop::stop,
};
use crate::SessionHandle;

async fn set_mode(harness: &Harness, handle: &SessionHandle, mode: Mode) {
    let policy = SetPolicy::new(
        Some(mode),
        ProfileChoice::Keep,
        TimeoutChoice::Keep,
        Vec::new(),
    )
    .expect("policy");
    let item = try_submit(handle, turn_lane(TurnPayload::SetPolicy(policy)))
        .await
        .expect("mode enqueued");
    harness.wait_item(item, ItemState::is_terminal).await;
}

/// A script round whose reasoning state is too large to be stored inline.
fn reasoned(id: &str, code: serde_json::Value) -> Vec<Step> {
    let json = format!("[{{\"data\":\"{}\"}}]", "x".repeat(60_000));
    let format = ReplayFormat::OpenRouterReasoningDetailsV1;
    let state = ReplayState::try_new(format, json).expect("state");
    let mut steps = vec![Step::Event(ModelEvent::ReplayState(state))];
    steps.extend(script_round(id, code));
    steps
}

/// Modes, a refused write, a failure, a stop and a restart leave what was sent as it was.
#[tokio::test(flavor = "multi_thread")]
async fn a_request_starts_with_the_one_before_and_the_prompt_stays() {
    let half_done = json!({"calls": [["run_command", "{}"], ["hang", "{}"]], "batch": 1});
    let scripts = vec![
        reasoned("one", json!(["read", "{}"])),
        text_round("ok"),
        reasoned("two", json!(["write", "{}"])),
        text_round("refused"),
        vec![Step::Fail(agent::ErrorKind::InvalidRequest, "no")],
        reasoned("three", half_done),
        text_round("back"),
        text_round("again"),
    ];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    let command = Act::Command(Command {
        status: Ended::Ok,
        output: b"built".to_vec(),
        last_words: None,
        lost: false,
    });
    harness.with_tools(vec![
        tool("read", Effect::ReadWorkspace, Act::Reply),
        tool("write", Effect::WriteWorkspace, Act::Reply),
        tool("run_command", Effect::ReadWorkspace, command),
        tool("hang", Effect::ReadWorkspace, Act::SpoolAndHang(Vec::new())),
    ]);
    let (handle, _exit) = harness.start().await;
    for (mode, state) in [
        (Mode::Agent, StateKind::Succeeded),
        (Mode::Ask, StateKind::Succeeded),
        (Mode::Plan, StateKind::Failed),
    ] {
        set_mode(&harness, &handle, mode).await;
        let item = enqueue(&handle, "go").await;
        let row = harness.wait_item(item, ItemState::is_terminal).await;
        assert_eq!(row.state().kind(), state, "{mode:?}");
    }
    let stopped = enqueue(&handle, "build").await;
    wait_calls(&harness.provider, 6).await;
    wait_events(&handle, |events| {
        let hangs = |event: &SessionEvent| matches!(event, SessionEvent::ToolCallRequested(call) if call.tool_name.as_str() == "hang");
        let id = events.iter().find(|event| hangs(event));
        let Some(SessionEvent::ToolCallRequested(call)) = id else {
            return false;
        };
        events.iter().any(|event| {
            matches!(event, SessionEvent::ToolCallStarted(started) if started.tool_call_id == call.tool_call_id)
        })
    })
    .await;
    stop(&handle, StopScope::RunningTurn).await;
    harness.wait_item(stopped, ItemState::is_terminal).await;
    let item = enqueue(&handle, "go on").await;
    harness.wait_item(item, ItemState::is_terminal).await;
    harness.crash().await;
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "and on").await;
    harness.wait_item(item, ItemState::is_terminal).await;

    let requests = harness.provider.requests.lock().expect("lock").clone();
    assert_eq!(requests.len(), 8);
    let system = requests[0].system().expect("system");
    assert!(
        system.contains("write") && !system.contains("mode is"),
        "{system}"
    );
    for pair in requests.windows(2) {
        assert_eq!(pair[0].system(), pair[1].system());
        assert_eq!(pair[0].tools(), pair[1].tools());
        let (before, after) = (pair[0].messages(), pair[1].messages());
        assert!(after.len() > before.len());
        assert!(*before == after[..before.len()], "{before:?}\n{after:?}");
    }
    let last = requests[7].messages();
    let texts: Vec<&str> = last
        .iter()
        .filter_map(|message| match message {
            ChatMessage::User { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    let told = |part: &str| texts.iter().filter(|text| text.contains(part)).count();
    for once in [
        "the mode is now \"Do the work\"",
        "the mode is now \"Answer questions\"",
        "the mode is now \"Plan first\"",
        "the previous turn failed",
        "the previous turn was stopped by the user",
        "with the result kept: run_command",
    ] {
        assert_eq!(told(once), 1, "{once}\n{texts:#?}");
    }
    let replays = last.iter().filter(|message| {
        matches!(
            message,
            ChatMessage::Assistant {
                replay: Some(_),
                ..
            }
        )
    });
    assert_eq!(replays.count(), 3);
}
