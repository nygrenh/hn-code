//! Pointer and keyboard gestures belong to the item where they started.
use crate::prelude::*;

use std::time::Instant;

use iced::keyboard::{self, Key, Location, Modifiers, key};
use iced::{Element, Event, Font, Length, Pixels, Point, Size, mouse};
use iced_runtime::user_interface::{Cache, UserInterface};

use crate::app::Message;
use crate::settings::Settings;
use crate::theme::Pal;
use crate::ui::{Action, ActionKind, ActionState, Ctx, Look, SizeClass};

use super::{gate, item_gate};

fn row(owner: &str, action: Message) -> Element<'static, Message> {
    let ctx = Ctx {
        look: Look::new(Pal::new(true), &Settings::default()),
        size: SizeClass::Compact,
        now: Instant::now(),
    };
    let control = Action::new("Revoke", ActionKind::Danger, ActionState::Enabled(action));
    item_gate(control.view(ctx), owner.to_owned())
}

#[test]
fn keyed_row_can_transition_from_stateless_content_to_a_gate() {
    use iced::widget::text;

    use crate::ui::keyed_column;

    let mut renderer =
        iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(Font::DEFAULT, Pixels(14.0)));
    let size = Size::new(360.0, 120.0);
    let running: Element<'static, Message> = text("running").into();
    let ui = UserInterface::build(
        keyed_column(vec![(1_u8, running)]).width(Length::Fill),
        size,
        Cache::default(),
        &mut renderer,
    );

    let finished: Element<'static, Message> = gate(text("finished").into(), true);
    let _ui = UserInterface::build(
        keyed_column(vec![(1_u8, finished)]).width(Length::Fill),
        size,
        ui.into_cache(),
        &mut renderer,
    );
}

#[test]
fn replacing_a_row_clears_the_previous_press_and_focus() {
    let mut renderer =
        iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(Font::DEFAULT, Pixels(14.0)));
    let size = Size::new(360.0, 120.0);
    let at = mouse::Cursor::Available(Point::new(10.0, 10.0));
    let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
    let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
    let enter = Key::Named(key::Named::Enter);
    let enter = Event::Keyboard(keyboard::Event::KeyPressed {
        key: enter.clone(),
        modified_key: enter,
        physical_key: key::Physical::Code(key::Code::Enter),
        location: Location::Standard,
        modifiers: Modifiers::default(),
        text: None,
        repeat: false,
    });
    let mut clipboard = iced::advanced::clipboard::Null;
    let mut messages = Vec::new();

    let mut ui = UserInterface::build(
        row("invite-a", Message::ResetLayout),
        size,
        Cache::default(),
        &mut renderer,
    );
    let _ = ui.update(
        std::slice::from_ref(&press),
        at,
        &mut renderer,
        &mut clipboard,
        &mut messages,
    );
    let mut ui = UserInterface::build(
        row("invite-a", Message::ResetLayout),
        size,
        ui.into_cache(),
        &mut renderer,
    );
    let _ = ui.update(
        std::slice::from_ref(&release),
        at,
        &mut renderer,
        &mut clipboard,
        &mut messages,
    );
    assert!(matches!(messages.as_slice(), [Message::ResetLayout]));
    messages.clear();

    let _ = ui.update(&[press], at, &mut renderer, &mut clipboard, &mut messages);
    let mut ui = UserInterface::build(
        row("invite-b", Message::ToggleSidebar),
        size,
        ui.into_cache(),
        &mut renderer,
    );
    let _ = ui.update(
        &[release, enter],
        at,
        &mut renderer,
        &mut clipboard,
        &mut messages,
    );
    assert!(messages.is_empty());
}

#[test]
fn sidebar_search_leaves_registered_shortcuts_to_the_app() {
    use crate::app::{App, Layer};
    use crate::model::Model;
    use crate::persist::UiState;
    use iced::event::Status;

    let mut app = App::new(Model::default(), UiState::default(), false, None);
    let size = Size::new(900.0, 620.0);
    app.viewport = size;
    app.sidebar = true;
    app.apply_settings(crate::settings::Settings {
        reduce_motion: true,
        ..app.appearance.settings()
    });
    app.search = "old".into();

    let mut renderer =
        iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(Font::DEFAULT, Pixels(14.0)));
    let mut ui = UserInterface::build(app.view(), size, Cache::default(), &mut renderer);
    let mut focus =
        crate::ui::focus_control_operation(iced::widget::Id::new(crate::sidebar::SEARCH_ID));
    ui.operate(&renderer, &mut focus);

    let pressed = |value: &'static str, physical, modifiers| keyboard::Event::KeyPressed {
        key: Key::Character(value.into()),
        modified_key: Key::Character(value.into()),
        physical_key: key::Physical::Code(physical),
        location: Location::Standard,
        modifiers,
        text: Some(value.into()),
        repeat: false,
    };
    let settings = pressed(",", key::Code::Comma, Modifiers::COMMAND);
    let mut clipboard = iced::advanced::clipboard::Null;
    let mut messages = Vec::new();
    let (_, statuses) = ui.update(
        &[
            Event::Keyboard(keyboard::Event::ModifiersChanged(Modifiers::COMMAND)),
            Event::Keyboard(settings.clone()),
        ],
        mouse::Cursor::Unavailable,
        &mut renderer,
        &mut clipboard,
        &mut messages,
    );
    let status = statuses.get(1).copied().expect("settings key status");
    assert_eq!(status, Status::Ignored);
    assert!(messages.is_empty());

    let _ = ui.update(
        &[
            Event::Keyboard(pressed("a", key::Code::KeyA, Modifiers::COMMAND)),
            Event::Keyboard(keyboard::Event::ModifiersChanged(Modifiers::empty())),
            Event::Keyboard(pressed(",", key::Code::Comma, Modifiers::empty())),
        ],
        mouse::Cursor::Unavailable,
        &mut renderer,
        &mut clipboard,
        &mut messages,
    );
    assert!(matches!(
        messages.as_slice(),
        [Message::SearchChanged(text), Message::Logo(crate::logo::LogoMsg::Typed)] if text == ","
    ));
    drop(ui);

    drop(app.update(Message::Key(settings, status)));
    assert!(matches!(app.layers.top(), Some(Layer::Settings(_))));
    assert_eq!(app.search, "old");
}
