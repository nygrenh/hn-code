//! Keys pressed while a question appears never answer it.
use std::time::Duration;

use hn_code_tui_inline::{
    ApprovalRequest, ChoicePrompt, ComposerKey, InlineOptions, InlineTerminal, PromptAction,
    PromptKey, QUIET, QueuePanel,
};

use crate::common::{Clock, Vt, approval};

const MOMENT: Duration = Duration::from_millis(100);

fn started() -> (Vt, InlineTerminal<Vt>, Clock) {
    let vt = Vt::new(12, 100);
    let clock = Clock::default();
    let time = clock.clone();
    let ui = InlineTerminal::new(vt.clone(), InlineOptions::new()).unwrap();
    (vt, ui.with_clock(move || time.now()), clock)
}

fn question() -> ChoicePrompt {
    ChoicePrompt::new("Which model?")
        .with_choice('o', "old")
        .with_choice('n', "new")
}

fn char(ch: char) -> ComposerKey {
    ComposerKey::Char(ch)
}

fn prompt(ui: &mut InlineTerminal<Vt>, ch: char) -> PromptAction {
    ui.prompt_key(PromptKey::Key(char(ch)))
}

fn shows(vt: &Vt, row: &str) -> bool {
    vt.screen().iter().any(|shown| shown.trim() == row)
}

#[test]
fn typing_across_a_question_answers_nothing_and_loses_nothing() {
    let (vt, mut ui, clock) = started();
    ui.composer_mut().set_text("do ");
    ui.set_choice(Some(question()));
    // Pressed before it was drawn, however long ago that was asked for.
    clock.advance(QUIET);
    assert_eq!(ui.choice_key(&char('n')), None);
    ui.draw(None).unwrap();
    for ch in "o no".chars() {
        clock.advance(QUIET.saturating_sub(MOMENT));
        assert_eq!(ui.choice_key(&char(ch)), None, "{ch}");
        ui.draw(None).unwrap();
        assert!(shows(&vt, "Ready in a moment: o old   n new"));
    }
    assert_eq!(ui.choice_key(&ComposerKey::Submit), None);
    assert_eq!(ui.composer().text(), "do no no");

    assert_eq!(ui.opens_at(), Some(clock.now() + QUIET));
    clock.advance(QUIET);
    ui.draw(None).unwrap();
    assert!(shows(&vt, "o old   n new"));
    assert_eq!(ui.opens_at(), None);
    assert_eq!(ui.choice_key(&char('n')), Some('n'));
    assert_eq!(ui.composer().text(), "do no no");
}

#[test]
fn typing_across_an_approval_answers_nothing_and_loses_nothing() {
    let (vt, mut ui, clock) = started();
    ui.set_approval(Some(ApprovalRequest::new(&approval(1))));
    ui.draw(None).unwrap();
    for ch in "add yarn".chars() {
        assert_eq!(prompt(&mut ui, ch), PromptAction::Edited, "{ch}");
        clock.advance(MOMENT);
    }
    let enter = ui.prompt_key(PromptKey::Key(ComposerKey::Submit));
    assert_eq!(enter, PromptAction::Edited);
    assert!(!ui.prompt().unwrap().sent());
    assert!(!ui.prompt().unwrap().editing_reason());
    assert_eq!(ui.composer().text(), "add yarn");
    assert!(shows(
        &vt,
        "Ready in a moment: a approve   d deny   Esc stop"
    ));
    clock.advance(QUIET);
    ui.draw(None).unwrap();
    assert!(shows(&vt, "a approve   d deny   Esc stop"));
    let approved = PromptAction::Approve { remember: false };
    assert_eq!(prompt(&mut ui, 'a'), approved);
}

#[test]
fn pasted_text_never_answers() {
    let (_vt, mut ui, clock) = started();
    let paste = || ComposerKey::Paste("o".to_owned());
    ui.set_choice(Some(question()));
    ui.draw(None).unwrap();
    assert_eq!(ui.choice_key(&paste()), None);
    assert_eq!(ui.composer().text(), "o");
    clock.advance(QUIET);
    assert_eq!(ui.choice_key(&paste()), None);

    ui.set_approval(Some(ApprovalRequest::new(&approval(1))));
    ui.draw(None).unwrap();
    for _ in 0..2 {
        let pasted = ui.prompt_key(PromptKey::Key(ComposerKey::Paste("a".to_owned())));
        assert_eq!(pasted, PromptAction::Edited);
        clock.advance(QUIET);
    }
    assert!(!ui.prompt().unwrap().sent());
}

#[test]
fn each_new_question_waits_and_the_same_one_does_not_again() {
    let (_vt, mut ui, clock) = started();
    let request = |n, total| ApprovalRequest::new(&approval(n)).with_queue(1, total);
    ui.set_choice(Some(question()));
    ui.set_approval(Some(request(1, 2)));
    ui.draw(None).unwrap();
    clock.advance(QUIET);
    ui.draw(None).unwrap();
    ui.set_approval(Some(request(1, 3)));
    let approved = PromptAction::Approve { remember: false };
    assert_eq!(prompt(&mut ui, 'a'), approved);

    ui.set_approval(Some(request(2, 2)));
    ui.draw(None).unwrap();
    assert_eq!(prompt(&mut ui, 'a'), PromptAction::Edited);
    // Looking at the next one answers nothing, so it needs no wait.
    assert_eq!(prompt(&mut ui, '\t'), PromptAction::Next);
    assert!(ui.composer().is_empty(), "nothing was being written");

    // The question under it has the keys again.
    ui.set_approval(None);
    ui.draw(None).unwrap();
    assert_eq!(ui.choice_key(&char('n')), None);
    clock.advance(QUIET);
    assert_eq!(ui.choice_key(&char('n')), Some('n'));
}

#[test]
fn a_question_waits_when_a_panel_gives_the_keys_back_and_after_a_suspend() {
    let (_vt, mut ui, clock) = started();
    let mut panel = QueuePanel::default();
    panel.set_focused(true);
    ui.set_queue(Some(panel));
    ui.set_choice(Some(question()));
    ui.draw(None).unwrap();
    clock.advance(QUIET);
    ui.queue_mut().unwrap().set_focused(false);
    assert_eq!(ui.choice_key(&char('o')), None);
    ui.draw(None).unwrap();
    clock.advance(QUIET);
    ui.suspend().unwrap();
    assert_eq!(ui.choice_key(&char('o')), None);
    ui.draw(None).unwrap();
    assert_eq!(ui.choice_key(&char('o')), None);
    clock.advance(QUIET);
    assert_eq!(ui.choice_key(&char('o')), Some('o'));
}
