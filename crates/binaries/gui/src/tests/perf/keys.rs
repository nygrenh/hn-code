//! What a key costs, and that every shortcut still arrives with a field focused.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::keyboard::{self, Key, Location, Modifiers, key, key::Named};
use iced::{Event, window};

use super::work::SMALL;
use super::{Rig, WIDTH, cursor, frame};
use crate::app::{Layer, Message, key_event};
use crate::conversation::INPUT_ID;
use crate::logo::LogoMsg;

fn pressed(key: Key, text: Option<&str>, modifiers: Modifiers) -> Event {
    let code = match key.as_ref() {
        Key::Character("a") => key::Code::KeyA,
        _ => key::Code::Fn,
    };
    Event::Keyboard(keyboard::Event::KeyPressed {
        key: key.clone(),
        modified_key: key,
        physical_key: key::Physical::Code(code),
        location: Location::Standard,
        modifiers,
        text: text.map(Into::into),
        repeat: false,
    })
}

fn released(key: Key) -> Event {
    Event::Keyboard(keyboard::Event::KeyReleased {
        key: key.clone(),
        modified_key: key,
        physical_key: key::Physical::Code(key::Code::KeyA),
        location: Location::Standard,
        modifiers: Modifiers::default(),
    })
}

fn character(c: &str) -> Key {
    Key::Character(c.into())
}

/// Shift, a capital letter and both releases, as a window delivers them.
fn shifted_a() -> [Event; 5] {
    let shift = Key::Named(Named::Shift);
    [
        pressed(shift.clone(), None, Modifiers::SHIFT),
        Event::Keyboard(keyboard::Event::ModifiersChanged(Modifiers::SHIFT)),
        pressed(character("a"), Some("A"), Modifiers::SHIFT),
        released(character("a")),
        released(shift),
    ]
}

/// Sends `events` with `field` focused: the message batches, each of which costs a rebuild.
fn batches(rig: &mut Rig, field: &'static str, events: &[Event]) -> Vec<Vec<Message>> {
    rig.show(WIDTH, |harness| {
        frame(harness, &[]);
        harness.focus(field);
        let mut batches = Vec::new();
        for event in events {
            let (widgets, status) = harness.dispatch(event.clone(), cursor());
            batches.push(widgets);
            let listened = key_event(event.clone(), status, window::Id::unique());
            batches.push(listened.into_iter().collect());
        }
        batches.retain(|batch| !batch.is_empty());
        batches
    })
}

#[test]
fn a_printable_key_in_the_composer_costs_one_rebuild() {
    let mut rig = Rig::new(SMALL);
    let batches = batches(&mut rig, INPUT_ID, &shifted_a());
    assert_eq!(batches.len(), 1, "{batches:?}");
    let batch = &batches[0];
    assert!(
        batch.iter().any(|m| matches!(m, Message::Edit(_))),
        "{batch:?}"
    );
    assert!(
        batch
            .iter()
            .any(|m| matches!(m, Message::Logo(LogoMsg::Typed))),
        "the logo hears typing: {batch:?}"
    );
}

#[test]
fn a_printable_key_in_the_search_field_costs_one_rebuild() {
    let mut rig = Rig::new(SMALL);
    let batches = batches(&mut rig, crate::sidebar::SEARCH_ID, &shifted_a());
    assert_eq!(batches.len(), 1, "{batches:?}");
    assert!(
        matches!(
            batches[0].as_slice(),
            [Message::SearchChanged(_), Message::Logo(LogoMsg::Typed)]
        ),
        "{batches:?}"
    );
}

#[test]
fn shortcuts_and_navigation_keys_arrive_from_a_focused_composer() {
    let command = Modifiers::COMMAND;
    let moving = Modifiers::ALT | Modifiers::SHIFT;
    let named = |name| Key::Named(name);
    let keys = [
        (character("k"), command),
        (character("b"), command),
        (character("t"), command),
        (character(","), command),
        (character("."), command),
        (named(Named::ArrowLeft), moving),
        (named(Named::ArrowRight), moving),
        (named(Named::ArrowUp), moving),
        (named(Named::ArrowDown), moving),
        (named(Named::Escape), Modifiers::default()),
        (named(Named::Tab), Modifiers::default()),
        (named(Named::Tab), Modifiers::SHIFT),
        (named(Named::ArrowUp), Modifiers::default()),
        (named(Named::ArrowDown), Modifiers::default()),
    ];
    let mut rig = Rig::new(SMALL);
    for (key, modifiers) in keys {
        let event = pressed(key.clone(), None, modifiers);
        let sent = batches(&mut rig, INPUT_ID, &[event]);
        assert!(
            sent.iter().flatten().any(|m| matches!(m, Message::Key(..))),
            "{key:?} {modifiers:?}: {sent:?}"
        );
    }
}

#[test]
fn the_palette_opens_from_a_focused_composer_and_takes_its_keys() {
    let mut rig = Rig::new(SMALL);
    let shortcut = [pressed(character("k"), None, Modifiers::COMMAND)];
    for message in batches(&mut rig, INPUT_ID, &shortcut).concat() {
        rig.update(message);
    }
    assert!(matches!(rig.app.layers.top(), Some(Layer::Palette(_))));
}
