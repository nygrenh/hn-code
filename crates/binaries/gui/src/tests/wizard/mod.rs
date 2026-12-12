//! Creation wizard navigation, blocked steps, keys and chrome.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::keyboard::{self, Key, Location, Modifiers, key};

use crate::wizard::{Effect, Flow, Nav, nav_key};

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
    assert_eq!(f.update(Nav::Primary, false), Effect::Moved);
    assert_eq!(f.current(), 1);
    assert_eq!(f.update(Nav::Back, false), Effect::Moved);
    assert_eq!(f.current(), 0);
    assert_eq!(f.update(Nav::Primary, false), Effect::Moved);
    assert_eq!(f.update(Nav::Primary, false), Effect::Moved);
    assert!(f.is_last());
}

#[test]
fn escape_requests_close_without_stepping_back() {
    let mut f = flow();
    f.update(Nav::Primary, false);
    assert_eq!(f.update(Nav::Esc, false), Effect::Cancel);
    assert_eq!(f.current(), 1);
    assert_eq!(f.update(Nav::Discard, false), Effect::Cancel);
}

#[test]
fn first_step_allows_cancel_via_escape_or_cancel_pressed() {
    let mut f = flow();
    assert_eq!(f.update(Nav::Esc, false), Effect::Cancel);
    let mut f = flow();
    assert_eq!(f.update(Nav::Cancel, false), Effect::Cancel);
}

#[test]
fn a_blocked_primary_stays_put_and_reveals_errors() {
    let mut f = flow();
    assert!(!f.attempted());
    assert_eq!(f.update(Nav::Primary, true), Effect::None);
    assert_eq!(f.current(), 0);
    assert!(f.attempted());
    assert_eq!(f.update(Nav::Primary, false), Effect::Moved);
    assert!(!f.attempted(), "a new step starts without errors");
}

#[test]
fn the_review_edit_link_jumps_back_and_keeps_going_forward_possible() {
    let mut f = flow();
    f.update(Nav::Primary, false);
    f.update(Nav::Primary, false);
    assert_eq!(f.update(Nav::Edit(0), false), Effect::Moved);
    assert_eq!(f.current(), 0);
    assert_eq!(
        f.update(Nav::Edit(2), false),
        Effect::None,
        "only earlier steps"
    );
}

#[test]
fn primary_on_review_requests_submission_and_leaves_navigation_in_place() {
    let mut f = flow();
    f.update(Nav::Primary, false);
    f.update(Nav::Primary, false);
    assert_eq!(f.update(Nav::Primary, false), Effect::Submit);
    assert_eq!(f.current(), 2);
}

#[test]
fn tab_keys_request_focus_moves() {
    let mut f = flow();
    assert_eq!(f.update(Nav::Next, false), Effect::Focus(true));
    assert_eq!(f.update(Nav::Previous, false), Effect::Focus(false));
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
    use crate::ui::{Ctx, Look, SizeClass};
    use crate::wizard::{Chrome, StepContent, frame};

    let l = Ctx {
        look: Look::new(Pal::new(true), &crate::settings::Settings::default()),
        size: SizeClass::Medium,
        now: std::time::Instant::now(),
    };
    let f = flow();
    let body = || iced::widget::text("body").into();
    for (body, blocked) in [
        (StepContent::Fields(body()), Some("Fill in the name".into())),
        (StepContent::Submitting(body()), None),
        (StepContent::Retry(body()), None),
    ] {
        drop(frame(
            l,
            Chrome {
                title: "Test",
                flow: &f,
                body,
                primary: "Next",
                blocked,
                cancel: Some("Cancel"),
                back: true,
                wrap: |_| crate::app::Message::Noop,
            },
        ));
    }
}
