//! History keys, slash commands, queue/conflict routing in the render thread,
//! and `follow --stream` deltas.
use crate::prelude::*;

use std::sync::{Arc, Mutex};
use std::time::Instant;

use client_state::re_exports::{ProfileId, TurnId};
use client_state::view::{
    ConflictResolution, Delivery, IntentId, Mode, SessionView, TurnOutcome, TurnOverrides,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tui_inline::{ComposerKey, InlineOptions, InlineTerminal, QUIET, TermSize, TerminalBackend};

use super::transcript::{FIRST, TURN, completed, finished, open, running, view};
use crate::plain::JsonSink;
use crate::tui::commands::{ModelChoice, Slash, next_text, parse};
use crate::tui::history::{branch_target, last_message, regenerate_target};
use crate::tui::keys::{KeyAction, map_key};
use crate::tui::render::{RenderMsg, Shown, UiEvent, apply};

const OLD: TurnId = TurnId::from_bytes([31; 16]);
const NEW: TurnId = TurnId::from_bytes([32; 16]);
const CHILD: TurnId = TurnId::from_bytes([33; 16]);

/// Root `TURN` with children `OLD` and `NEW`; `NEW` has child `CHILD`.
fn branched(active: &[TurnId]) -> SessionView {
    let mut view = view(
        &[(FIRST, completed("root"))],
        finished(TurnOutcome::Completed),
    );
    let root = view.turns[0].as_ref().clone();
    for (id, parent) in [(OLD, TURN), (NEW, TURN), (CHILD, NEW)] {
        let mut turn = root.clone();
        turn.id = id;
        turn.parent = Some(parent);
        view.turns.push(Arc::new(turn));
    }
    view.active_path = active.to_vec();
    view.active_leaf = active.last().copied();
    view
}

#[test]
fn branch_keys_pick_the_newest_leaf_of_the_neighbouring_sibling() {
    let on_old = branched(&[TURN, OLD]);
    assert_eq!(branch_target(&on_old, true), Some(CHILD));
    assert_eq!(branch_target(&on_old, false), None, "no earlier sibling");
    let on_new = branched(&[TURN, NEW, CHILD]);
    assert_eq!(branch_target(&on_new, false), Some(OLD));
    assert_eq!(branch_target(&on_new, true), None, "no later sibling");
    let linear = view(&[(FIRST, completed("x"))], finished(TurnOutcome::Completed));
    assert_eq!(branch_target(&linear, true), None, "no fork");
}

#[test]
fn regenerate_and_edit_target_the_last_turn_once_it_finished() {
    let done = view(&[(FIRST, completed("x"))], finished(TurnOutcome::Completed));
    assert_eq!(regenerate_target(&done), Some(TURN));
    assert_eq!(
        last_message(&done),
        Some((TURN, String::from("what is hn-code?")))
    );
    let busy = view(&[(FIRST, open("x"))], running());
    assert_eq!(
        regenerate_target(&busy),
        None,
        "a running turn is not regenerated"
    );
}

#[test]
fn history_and_queue_keys_map_to_actions() {
    let table = [
        (
            KeyCode::Char('o'),
            KeyModifiers::CONTROL,
            KeyAction::ToggleQueue,
        ),
        (
            KeyCode::Char('r'),
            KeyModifiers::CONTROL,
            KeyAction::Regenerate,
        ),
        (
            KeyCode::Char('t'),
            KeyModifiers::CONTROL,
            KeyAction::ToggleCalls,
        ),
        (KeyCode::Char('e'), KeyModifiers::ALT, KeyAction::EditLast),
        (KeyCode::Left, KeyModifiers::ALT, KeyAction::Branch(false)),
        (KeyCode::Right, KeyModifiers::ALT, KeyAction::Branch(true)),
    ];
    for (code, modifiers, action) in table {
        assert_eq!(map_key(&KeyEvent::new(code, modifiers)), action, "{code:?}");
    }
}

#[test]
fn slash_commands_set_per_turn_overrides_or_explain_usage() {
    let profile = ProfileId::from_bytes([5; 16]);
    assert_eq!(parse("hello"), None);
    assert_eq!(parse("/quit"), Some(Slash::Quit));
    assert_eq!(parse(" /stop "), Some(Slash::Stop));
    assert_eq!(parse("/mode plan"), Some(Slash::Mode(Some(Mode::Plan))));
    assert_eq!(parse("/mode default"), Some(Slash::Mode(None)));
    assert_eq!(
        parse(&format!("/model {profile}")),
        Some(Slash::Model(ModelChoice::Id(profile)))
    );
    assert_eq!(
        parse("/model fast"),
        Some(Slash::Model(ModelChoice::Name(String::from("fast"))))
    );
    assert_eq!(
        parse("/model default"),
        Some(Slash::Model(ModelChoice::Default))
    );
    for bad in ["/mode", "/mode chaos", "/model a b", "/teleport"] {
        assert!(matches!(parse(bad), Some(Slash::Unknown(_))), "{bad}");
    }
    let next = TurnOverrides {
        profile: None,
        mode: Some(Mode::Ask),
    };
    assert_eq!(
        next_text(&next),
        "next response: answer questions, session model"
    );
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Blank;

impl TerminalBackend for Blank {
    fn size(&self) -> Result<TermSize, tui_inline::Error> {
        Ok(TermSize::new(60, 16))
    }

    fn write_frame(&mut self, _bytes: &[u8]) -> Result<(), tui_inline::Error> {
        Ok(())
    }
}

pub(crate) fn terminal() -> InlineTerminal<Blank> {
    let terminal = InlineTerminal::new(Blank, InlineOptions::new()).unwrap();
    // Every look at the clock is a quiet moment later.
    let now = Mutex::new(Instant::now());
    terminal.with_clock(move || {
        let mut now = now.lock().unwrap();
        *now += QUIET;
        *now
    })
}

/// Applies `message` and draws, as the render thread does.
pub(crate) fn step(
    terminal: &mut InlineTerminal<Blank>,
    shown: &mut Shown,
    message: RenderMsg,
) -> Option<UiEvent> {
    let event = apply(terminal, shown, message).unwrap();
    terminal.draw(None).unwrap();
    event
}

#[test]
fn a_conflict_prompt_takes_keys_until_answered_then_the_next_one_shows() {
    let mut terminal = terminal();
    let mut shown = Shown::default();
    for (n, text) in [(1, "first"), (2, "second")] {
        let message = RenderMsg::Conflict(IntentId::new(n), text.to_owned());
        assert!(step(&mut terminal, &mut shown, message).is_none());
    }
    assert_eq!(
        terminal.choice().map(|choice| choice.question()),
        Some("first")
    );
    let ignored = step(
        &mut terminal,
        &mut shown,
        RenderMsg::Key(ComposerKey::Char('x')),
    );
    assert!(ignored.is_none());
    assert!(
        terminal.composer().is_empty(),
        "keys do not reach the composer"
    );
    let rebased = step(
        &mut terminal,
        &mut shown,
        RenderMsg::Key(ComposerKey::Char('r')),
    );
    assert!(matches!(
        rebased,
        Some(UiEvent::Resolve { intent, resolution: ConflictResolution::Rebase }) if intent == IntentId::new(1)
    ));
    assert_eq!(
        terminal.choice().map(|choice| choice.question()),
        Some("second")
    );
    let settled = RenderMsg::ConflictSettled(IntentId::new(2));
    step(&mut terminal, &mut shown, settled);
    assert!(
        terminal.choice().is_none(),
        "a settled change no longer asks"
    );
}

#[test]
fn edit_last_loads_the_message_and_submit_resends_it_as_a_branch() {
    let mut terminal = terminal();
    let mut shown = Shown::default();
    let done = view(&[(FIRST, completed("x"))], finished(TurnOutcome::Completed));
    apply(
        &mut terminal,
        &mut shown,
        RenderMsg::View(Some(Arc::new(done))),
    )
    .unwrap();
    let loaded = apply(&mut terminal, &mut shown, RenderMsg::EditLast).unwrap();
    assert!(matches!(loaded, Some(UiEvent::Notice(_))));
    assert_eq!(terminal.composer().text(), "what is hn-code?");
    apply(
        &mut terminal,
        &mut shown,
        RenderMsg::Key(ComposerKey::Char('!')),
    )
    .unwrap();
    let sent = apply(
        &mut terminal,
        &mut shown,
        RenderMsg::Submit(Delivery::NextTurn),
    )
    .unwrap();
    assert!(matches!(
        sent,
        Some(UiEvent::EditResend { turn, ref text }) if turn == TURN && text == "what is hn-code?!"
    ));
    apply(
        &mut terminal,
        &mut shown,
        RenderMsg::Key(ComposerKey::Char('n')),
    )
    .unwrap();
    let plain = apply(
        &mut terminal,
        &mut shown,
        RenderMsg::Submit(Delivery::NextTurn),
    )
    .unwrap();
    assert!(
        matches!(plain, Some(UiEvent::Submitted { .. })),
        "the edit applies once"
    );
}

#[test]
fn ctrl_o_on_an_empty_queue_says_so_and_esc_still_stops() {
    let mut terminal = terminal();
    let mut shown = Shown::default();
    let toggled = apply(&mut terminal, &mut shown, RenderMsg::ToggleQueue).unwrap();
    assert!(matches!(toggled, Some(UiEvent::Notice(_))));
    let escaped = apply(&mut terminal, &mut shown, RenderMsg::Escape).unwrap();
    assert!(matches!(escaped, Some(UiEvent::Stop)));
}

#[test]
fn branch_keys_without_another_branch_give_a_notice() {
    let mut terminal = terminal();
    let mut shown = Shown::default();
    let on_old = branched(&[TURN, OLD]);
    apply(
        &mut terminal,
        &mut shown,
        RenderMsg::View(Some(Arc::new(on_old))),
    )
    .unwrap();
    let next = apply(&mut terminal, &mut shown, RenderMsg::Branch(true)).unwrap();
    assert!(matches!(next, Some(UiEvent::SwitchBranch(leaf)) if leaf == CHILD));
    let previous = apply(&mut terminal, &mut shown, RenderMsg::Branch(false)).unwrap();
    assert!(matches!(previous, Some(UiEvent::Notice(_))));
}

#[test]
fn follow_stream_emits_each_appended_slice_once_then_the_final_block() {
    let mut sink = JsonSink::new().with_deltas(true);
    let deltas: Vec<_> = ["Hel", "Hello", "Hello", "Hello world"]
        .into_iter()
        .flat_map(|text| sink.records(&view(&[(FIRST, open(text))], running())))
        .filter(|record| record["type"] == "delta")
        .map(|record| {
            (
                record["offset"].as_u64().unwrap(),
                record["text"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        deltas,
        [
            (0, String::from("Hel")),
            (3, String::from("lo")),
            (5, String::from(" world"))
        ]
    );
    let done = view(
        &[(FIRST, completed("Hello world"))],
        finished(TurnOutcome::Completed),
    );
    let types: Vec<_> = sink
        .records(&done)
        .iter()
        .map(|record| record["type"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(types, ["block", "turn_finished"]);
    let mut quiet = JsonSink::new();
    let records = quiet.records(&view(&[(FIRST, open("Hel"))], running()));
    assert!(
        records.iter().all(|record| record["type"] != "delta"),
        "deltas are opt-in"
    );
}
