//! Tool rows and approval prompts in the sinks and the render thread.
use crate::prelude::*;

use std::sync::{Arc, Mutex};
use std::time::Instant;

use client_state::view::{ApprovalDecision, RuleMatcher};
use tokio::sync::mpsc;
use tui_inline::{
    BellPolicy, ComposerKey, InlineOptions, InlineTerminal, TermSize, TerminalBackend,
};

use super::transcript::{APPROVAL, FIRST, completed, running, tool_call, view, with_tool};
use crate::plain::{JsonSink, PlainSink};
use crate::tui::attention::{alert, pending_approval};
use crate::tui::render::{RenderMsg, UiEvent, render_loop};

fn waiting() -> client_state::view::SessionView {
    with_tool(
        view(&[(FIRST, completed("Running tests.\n"))], running()),
        tool_call(false),
    )
}

fn done() -> client_state::view::SessionView {
    let mut call = tool_call(true);
    call.approval = None;
    with_tool(
        view(&[(FIRST, completed("Running tests.\n"))], running()),
        call,
    )
}

#[test]
fn plain_sink_prompts_once_per_approval_and_prints_the_finished_tool_row() {
    let mut sink = PlainSink::new();
    let first = sink.lines(Some(&waiting()));
    let prompts: Vec<_> = first
        .iter()
        .filter(|line| line.starts_with("? approval"))
        .collect();
    assert_eq!(prompts.len(), 1, "{first:?}");
    assert!(prompts[0].contains("hn-code approve"), "{first:?}");
    assert!(prompts[0].contains(&APPROVAL.to_string()), "{first:?}");
    assert!(
        first.iter().all(|line| !line.contains("test result")),
        "an unfinished call is not printed: {first:?}"
    );
    assert!(
        sink.lines(Some(&waiting())).is_empty(),
        "the prompt prints once"
    );
    let finished = sink.lines(Some(&done()));
    for needle in [
        "● run_command",
        "done, exit 0, 1.2s",
        "test result: ok. 3 passed",
    ] {
        assert_eq!(
            finished.iter().filter(|line| line.contains(needle)).count(),
            1,
            "{needle} in {finished:?}"
        );
    }
    assert!(sink.lines(Some(&done())).is_empty());
}

#[test]
fn a_prompt_names_the_folder_of_a_command_below_the_top_one() {
    let prompt = |args: &str| {
        let mut call = tool_call(false);
        call.args = client_state::view::ContentView::Inline(args.to_owned());
        let view = with_tool(view(&[], running()), call);
        let lines = PlainSink::new().lines(Some(&view));
        lines
            .into_iter()
            .find(|line| line.starts_with("? approval"))
            .unwrap()
    };
    let below = prompt(r#"{"cwd":"crates/foo","command":"cargo test"}"#);
    assert!(below.contains(" (in crates/foo) "), "{below}");
    let top = prompt(r#"{"command":"cargo test"}"#);
    assert!(!top.contains("(in "), "{top}");
}

#[test]
fn json_sink_emits_the_approval_request_then_the_tool_call() {
    let mut sink = JsonSink::new();
    let first = sink.records(&waiting());
    let types: Vec<_> = first.iter().map(|record| record["type"].clone()).collect();
    assert_eq!(
        types,
        [
            "turn_started",
            "user_message",
            "block",
            "approval_requested"
        ]
    );
    assert_eq!(first[3]["approval"], APPROVAL.to_string());
    assert_eq!(first[3]["pending"], true);
    let second = sink.records(&done());
    assert_eq!(second.len(), 1, "{second:?}");
    assert_eq!(second[0]["type"], "tool_call");
    assert_eq!(second[0]["status"], "ok");
    assert_eq!(second[0]["exit_code"], 0);
}

/// A terminal that records every byte written.
#[derive(Clone, Debug, Default)]
struct Recorder(Arc<Mutex<Vec<u8>>>, Clock);

/// The render thread's time, which moves only when told.
#[derive(Clone, Debug)]
struct Clock(Arc<Mutex<Instant>>);

impl Default for Clock {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(Instant::now())))
    }
}

impl Recorder {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

impl TerminalBackend for Recorder {
    fn size(&self) -> Result<TermSize, tui_inline::Error> {
        Ok(TermSize::new(100, 12))
    }

    fn write_frame(&mut self, bytes: &[u8]) -> Result<(), tui_inline::Error> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(())
    }
}

/// A render thread over a recorder: its output, input, events and handle.
type Spawned = (
    Recorder,
    mpsc::Sender<RenderMsg>,
    mpsc::Receiver<UiEvent>,
    std::thread::JoinHandle<Result<(), Error>>,
);

fn spawn(options: InlineOptions) -> Spawned {
    let recorder = Recorder::default();
    let terminal = InlineTerminal::new(recorder.clone(), options).unwrap();
    let clock = recorder.1.clone();
    let terminal = terminal.with_clock(move || *clock.0.lock().unwrap());
    let (render, messages) = mpsc::channel(64);
    let (events, ui_events) = mpsc::channel(8);
    let thread = std::thread::spawn(move || render_loop(terminal, messages, &events));
    (recorder, render, ui_events, thread)
}

#[test]
fn render_thread_answers_the_prompt_with_the_shown_rule_and_a_deny_reason() {
    let (recorder, render, mut ui_events, thread) = spawn(InlineOptions::new());
    let view = waiting();
    let pending = pending_approval(&view, None, None).unwrap();
    render
        .blocking_send(RenderMsg::View(Some(Arc::new(view))))
        .unwrap();
    render
        .blocking_send(RenderMsg::Approval(Some(pending.clone())))
        .unwrap();
    wait_for(&recorder, "? allow run_command [run a command]");
    quiet_moment(&recorder, &render, &mut ui_events);
    wait_for(&recorder, "  a approve   d deny");
    // Keys go to the prompt, not the composer.
    render
        .blocking_send(RenderMsg::Key(ComposerKey::Char('x')))
        .unwrap();
    render
        .blocking_send(RenderMsg::Key(ComposerKey::Char('r')))
        .unwrap();
    let Some(UiEvent::Respond {
        approval,
        decision,
        remember,
    }) = ui_events.blocking_recv()
    else {
        panic!("approve and remember first");
    };
    assert_eq!(approval, APPROVAL);
    assert_eq!(decision, ApprovalDecision::Approve);
    assert_eq!(
        remember.unwrap().matcher,
        RuleMatcher::ArgvPrefix(vec![String::from("cargo")])
    );
    // A new prompt for the same approval after the answer: deny with a reason.
    render.blocking_send(RenderMsg::Approval(None)).unwrap();
    render
        .blocking_send(RenderMsg::Approval(Some(pending)))
        .unwrap();
    quiet_moment(&recorder, &render, &mut ui_events);
    let mut messages = vec![RenderMsg::Key(ComposerKey::Char('d'))];
    messages.extend(
        "flaky"
            .chars()
            .map(|ch| RenderMsg::Key(ComposerKey::Char(ch))),
    );
    messages.push(RenderMsg::Submit(client_state::view::Delivery::NextTurn));
    messages.push(RenderMsg::Approval(None));
    // Without a prompt, Esc stops the turn.
    messages.push(RenderMsg::Escape);
    messages.push(RenderMsg::Interrupt);
    for message in messages {
        render.blocking_send(message).unwrap();
    }
    let Some(UiEvent::Respond {
        decision, remember, ..
    }) = ui_events.blocking_recv()
    else {
        panic!("deny second");
    };
    assert_eq!(
        decision,
        ApprovalDecision::Deny {
            reason: String::from("flaky")
        }
    );
    assert!(remember.is_none());
    assert!(matches!(ui_events.blocking_recv(), Some(UiEvent::Stop)));
    assert!(matches!(ui_events.blocking_recv(), Some(UiEvent::Quit)));
    thread.join().unwrap().unwrap();
    let written = recorder.text();
    assert!(
        written.contains("r approve and remember run_command:run_process:argv=cargo"),
        "rule shown"
    );
}

/// Does what the event loop does when the render thread asks to be woken.
fn quiet_moment(
    recorder: &Recorder,
    render: &mpsc::Sender<RenderMsg>,
    ui_events: &mut mpsc::Receiver<UiEvent>,
) {
    let Some(UiEvent::WakeAt(at)) = ui_events.blocking_recv() else {
        panic!("a new question asks for a later draw");
    };
    *recorder.1.0.lock().unwrap() = at;
    render.blocking_send(RenderMsg::Wake).unwrap();
}

/// Waits, bounded, until `needle` was drawn.
fn wait_for(recorder: &Recorder, needle: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !recorder.text().contains(needle) {
        assert!(
            std::time::Instant::now() < deadline,
            "{needle} drawn in time"
        );
        std::thread::yield_now();
    }
}

#[test]
fn notifications_ring_for_approvals_and_ended_turns_and_name_other_sessions() {
    use client_state::re_exports::{ApprovalId, ItemId, ProjectId, SessionId, TurnId};
    use client_state::view::{Effects, FailureClass, Notification, NotifyKind, Q};

    let shown = waiting().session;
    let other = Q::new(shown.master(), SessionId::from_bytes([3; 16]));
    let notify = |session, kind| Notification {
        session,
        project: ProjectId::from_bytes([1; 16]),
        kind,
    };
    let turn = TurnId::from_bytes([1; 16]);
    let table = [
        (
            NotifyKind::AwaitingApproval {
                approval: ApprovalId::from_bytes([1; 16]),
                tool: String::from("run_command"),
                count: 1,
            },
            true,
        ),
        (NotifyKind::TurnFinished { turn }, true),
        (
            NotifyKind::TurnFailed {
                turn,
                class: FailureClass::Internal,
            },
            true,
        ),
        (
            NotifyKind::Interrupted {
                item: ItemId::from_bytes([1; 16]),
                effects: Effects::Possible,
            },
            false,
        ),
    ];
    for (kind, bell) in table {
        let here = alert(&notify(shown, kind.clone()), shown);
        assert_eq!(here.bell, bell, "{kind:?}");
        assert!(here.notice.is_none(), "the shown session needs no notice");
        let there = alert(&notify(other, kind.clone()), shown);
        assert_eq!(there.bell, bell, "{kind:?}");
        assert!(
            there.notice.unwrap().contains(&other.id().to_string()),
            "{kind:?}"
        );
    }
}

#[test]
fn render_thread_rings_the_bell_unless_it_is_off() {
    for (policy, bells) in [(BellPolicy::Ring, 1), (BellPolicy::Off, 0)] {
        let (recorder, render, mut ui_events, thread) =
            spawn(InlineOptions::new().with_bell(policy));
        render.blocking_send(RenderMsg::Bell).unwrap();
        render.blocking_send(RenderMsg::Interrupt).unwrap();
        assert!(matches!(ui_events.blocking_recv(), Some(UiEvent::Quit)));
        thread.join().unwrap().unwrap();
        assert_eq!(recorder.text().matches('\x07').count(), bells, "{policy:?}");
    }
}
