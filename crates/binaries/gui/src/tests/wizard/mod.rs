//! The shared wizard component: navigation, discard, blocked primary, phases, keys.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::keyboard::{self, Key, Location, Modifiers, key};

use crate::wizard::{Effect, Flow, Nav, PhaseState, Submission, nav_key};

fn flow() -> Flow {
    Flow::new(&["Provider", "Model", "Review"])
}

fn press(named: key::Named, modifiers: Modifiers) -> iced::Event {
    let key = Key::Named(named);
    iced::Event::Keyboard(keyboard::Event::KeyPressed {
        key: key.clone(),
        modified_key: key,
        physical_key: key::Physical::Unidentified(key::NativeCode::Unidentified),
        location: Location::Standard,
        modifiers,
        text: None,
        repeat: false,
    })
}

#[test]
fn primary_advances_and_back_returns_without_cancelling() {
    let mut f = flow();
    f.touch();
    assert_eq!(f.update(Nav::Primary, None), Effect::Moved);
    assert_eq!(f.current(), 1);
    assert_eq!(f.update(Nav::Back, None), Effect::Moved);
    assert_eq!(f.current(), 0);
    assert!(!f.confirming(), "back never asks to discard");
    assert_eq!(f.update(Nav::Primary, None), Effect::Moved);
    assert_eq!(f.update(Nav::Primary, None), Effect::Moved);
    assert!(f.is_last());
}

#[test]
fn escape_goes_back_then_confirms_before_discarding_a_dirty_draft() {
    let mut f = flow();
    f.touch();
    f.update(Nav::Primary, None);
    assert_eq!(f.update(Nav::Esc, None), Effect::Moved);
    assert_eq!(f.current(), 0);
    assert_eq!(f.update(Nav::Esc, None), Effect::None);
    assert!(f.confirming());
    assert_eq!(
        f.update(Nav::Esc, None),
        Effect::None,
        "esc dismisses the question"
    );
    assert!(!f.confirming());
    f.update(Nav::Cancel, None);
    assert!(f.confirming());
    assert_eq!(f.update(Nav::Discard, None), Effect::Cancel);
}

#[test]
fn a_clean_first_step_cancels_without_asking() {
    let mut f = flow();
    assert_eq!(f.update(Nav::Esc, None), Effect::Cancel);
    let mut f = flow();
    assert_eq!(f.update(Nav::Cancel, None), Effect::Cancel);
}

#[test]
fn typing_again_dismisses_the_discard_question() {
    let mut f = flow();
    f.touch();
    f.update(Nav::Cancel, None);
    assert!(f.confirming());
    f.touch();
    assert!(!f.confirming());
}

#[test]
fn a_blocked_primary_stays_put_and_reveals_errors() {
    let mut f = flow();
    assert!(!f.attempted());
    let blocked = Some("Choose a provider");
    assert_eq!(f.update(Nav::Primary, blocked), Effect::None);
    assert_eq!(f.current(), 0);
    assert!(f.attempted());
    assert_eq!(f.update(Nav::Primary, None), Effect::Moved);
    assert!(!f.attempted(), "a new step starts without errors");
}

#[test]
fn the_review_edit_link_jumps_back_and_keeps_going_forward_possible() {
    let mut f = flow();
    f.update(Nav::Primary, None);
    f.update(Nav::Primary, None);
    assert_eq!(f.update(Nav::Edit(0), None), Effect::Moved);
    assert_eq!(f.current(), 0);
    assert_eq!(
        f.update(Nav::Edit(2), None),
        Effect::None,
        "only earlier steps"
    );
}

#[test]
fn submitting_runs_phases_and_a_failed_phase_can_be_retried() {
    let mut f = flow();
    f.update(Nav::Primary, None);
    f.update(Nav::Primary, None);
    assert_eq!(f.update(Nav::Primary, None), Effect::Submit);
    f.submission.start(&["Register project", "Create session"]);
    assert!(f.submission.is_busy());
    assert_eq!(f.update(Nav::Esc, None), Effect::None, "no exit while busy");
    assert_eq!(f.update(Nav::Cancel, None), Effect::None);
    f.submission.set(0, PhaseState::Done);
    assert_eq!(f.submission.phases()[1].state, PhaseState::Running);
    f.submission
        .set(1, PhaseState::Failed("The master is not connected.".into()));
    assert!(!f.submission.is_busy());
    assert_eq!(f.submission.failed(), Some(1));
    assert_eq!(f.update(Nav::Primary, None), Effect::Retry(1));
    assert!(f.submission.is_busy());
    f.submission.set(1, PhaseState::Done);
    assert_eq!(f.submission, Submission::Done);
    assert_eq!(f.update(Nav::Primary, None), Effect::Finish);
}

#[test]
fn back_after_a_failed_submission_returns_to_the_review_with_values_intact() {
    let mut f = flow();
    f.touch();
    f.update(Nav::Primary, None);
    f.update(Nav::Primary, None);
    f.update(Nav::Primary, None);
    f.submission.start(&["Create"]);
    f.submission.set(0, PhaseState::Failed("nope".into()));
    assert_eq!(f.update(Nav::Back, None), Effect::Moved);
    assert_eq!(f.submission, Submission::Idle);
    assert_eq!(f.current(), 2);
}

#[test]
fn tab_keys_request_focus_moves() {
    let mut f = flow();
    assert_eq!(f.update(Nav::Next, None), Effect::Focus(true));
    assert_eq!(f.update(Nav::Previous, None), Effect::Focus(false));
}

#[test]
fn keys_map_to_navigation() {
    let none = Modifiers::default();
    assert_eq!(nav_key(&press(key::Named::Escape, none)), Some(Nav::Esc));
    assert_eq!(nav_key(&press(key::Named::Enter, none)), Some(Nav::Primary));
    assert_eq!(nav_key(&press(key::Named::Tab, none)), Some(Nav::Next));
    assert_eq!(
        nav_key(&press(key::Named::Tab, Modifiers::SHIFT)),
        Some(Nav::Previous)
    );
    assert_eq!(nav_key(&press(key::Named::Enter, Modifiers::CTRL)), None);
    assert_eq!(
        nav_key(&press(key::Named::ArrowUp, none)),
        Some(Nav::Previous)
    );
    assert_eq!(
        nav_key(&press(key::Named::ArrowDown, none)),
        Some(Nav::Next)
    );
    assert_eq!(nav_key(&press(key::Named::ArrowLeft, none)), None);
}

#[test]
fn the_frame_builds_for_every_state() {
    use crate::theme::Pal;
    use crate::ui::Look;
    use crate::wizard::{Chrome, frame};

    let l = Look::new(Pal::new(true), &crate::settings::Settings::default());
    let mut f = flow();
    f.touch();
    f.update(Nav::Cancel, None);
    let build = |f: &Flow, blocked: Option<String>| {
        drop(frame::<crate::app::Message>(
            l,
            Chrome {
                title: "Test",
                flow: f,
                body: iced::widget::text("body").into(),
                primary: "Next",
                blocked,
                cancel: Some("Cancel"),
                back: true,
                wrap: |_| crate::app::Message::Noop,
            },
        ));
    };
    build(&f, Some("Fill in the name".into()));
    f.submission.start(&["One", "Two"]);
    build(&f, None);
    f.submission.set(0, PhaseState::Failed("Could not".into()));
    build(&f, None);
}
