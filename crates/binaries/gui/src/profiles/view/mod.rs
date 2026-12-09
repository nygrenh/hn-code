//! The model profile screen: the list of profiles, or the wizard on its own page.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{Space, button, column, container, mouse_area, row, scrollable, text_input};
use iced::{Center, Color, Element, Fill, mouse};

use crate::app::{App, Message};
use crate::icons::Icon;
use crate::theme;
use crate::ui::{Look, SEMIBOLD};

use super::ProfilesMsg;

mod list;
mod page;
mod steps;

const PANEL_W: f32 = 600.0;
/// The list scrolls below this height.
const MAX_BODY_H: f32 = 620.0;

pub(super) fn msg(m: ProfilesMsg) -> Message {
    Message::Profiles(m)
}

/// A single-line text field. Enter is the wizard's key, not the field's.
pub(super) fn input<'a>(
    l: Look,
    hint: &'a str,
    value: &'a str,
    on: impl Fn(String) -> ProfilesMsg + 'a,
) -> text_input::TextInput<'a, Message> {
    text_input(hint, value)
        .on_input(move |s| msg(on(s)))
        .size(l.ui(13.0))
        .padding([7, 10])
        .style(theme::field(l.pal))
}

/// A small outlined button.
pub(super) fn small<'a>(l: Look, label: &'a str, on: Option<ProfilesMsg>) -> Element<'a, Message> {
    let p = l.pal;
    button(l.label(label, 12.0, if on.is_some() { p.text } else { p.faint }))
        .padding([4, 10])
        .style(theme::outline(p))
        .on_press_maybe(on.map(msg))
        .into()
}

/// The screen over a dimmed scrim.
pub(crate) fn view<'a>(
    app: &'a App,
    l: Look,
    state: &'a super::ProfileForm,
) -> Option<Element<'a, Message>> {
    if state.wizard {
        return Some(page::page(app, l, state));
    }
    let p = l.pal;
    let header = row![
        l.label("Model profiles", 15.0, p.text).font(SEMIBOLD),
        Space::new().width(Fill),
        l.icon_btn(Icon::X, 14.0, false, msg(ProfilesMsg::Close)),
    ]
    .align_y(Center);
    let mut body = column![list::list(app, l)]
        .spacing(14)
        .padding(iced::Padding {
            right: 10.0,
            ..Default::default()
        });
    if let Some(note) = &state.note {
        body = body.push(l.label(note.as_str(), 12.5, p.muted));
    }
    body = body.push(row![small(
        l,
        "Add a model profile",
        Some(ProfilesMsg::Add)
    )]);
    let content = column![
        header,
        container(scrollable(body).style(theme::scrollbar(p))).max_height(MAX_BODY_H),
    ]
    .spacing(14);
    let panel = container(content)
        .padding(20)
        .width(Fill)
        .style(move |_| container::Style {
            background: Some(p.surface.into()),
            border: iced::Border {
                color: p.border_strong,
                width: 1.0,
                radius: 14.0.into(),
            },
            ..Default::default()
        });
    // Presses on the panel must not reach the scrim.
    let panel = mouse_area(panel).on_press(Message::Noop);
    let dim = Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.5 } else { 0.28 });
    let layer = container(container(panel).max_width(PANEL_W).width(Fill))
        .width(Fill)
        .height(Fill)
        .align_x(Center)
        .align_y(Center)
        .padding(16)
        .style(theme::flat(dim));
    Some(
        mouse_area(layer)
            .on_press(msg(ProfilesMsg::Close))
            .interaction(mouse::Interaction::Idle)
            .into(),
    )
}
