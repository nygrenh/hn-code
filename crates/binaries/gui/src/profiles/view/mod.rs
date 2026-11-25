//! The model profile screen overlay: each master's profiles over the add form.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{Space, column, container, mouse_area, row, scrollable};
use iced::{Center, Color, Element, Fill, mouse};

use crate::app::{App, Message};
use crate::icons::Icon;
use crate::theme;
use crate::ui::{Look, SEMIBOLD};

use super::ProfilesMsg;

mod form;
mod list;
mod models;
mod params;
mod routing;
mod wizard;

const PANEL_W: f32 = 600.0;
/// The list and form scroll together below this height.
const MAX_BODY_H: f32 = 620.0;

fn msg(m: ProfilesMsg) -> Message {
    Message::Profiles(m)
}

/// The screen over a dimmed scrim; clicking the scrim closes it.
pub(crate) fn view<'a>(app: &'a App, l: Look) -> Option<Element<'a, Message>> {
    let state = app.profiles.as_ref()?;
    let p = l.pal;
    let header = row![
        l.label("Model profiles", 15.0, p.text).font(SEMIBOLD),
        Space::new().width(Fill),
        l.icon_btn(Icon::X, 14.0, false, msg(ProfilesMsg::Close)),
    ]
    .align_y(Center);
    let mut body = column![
        list::list(app, l),
        container(Space::new())
            .width(Fill)
            .height(1)
            .style(theme::flat(p.border)),
        form::form(app, l, state),
    ]
    .spacing(14)
    .padding(iced::Padding {
        right: 10.0,
        ..Default::default()
    });
    if state.offer_session {
        body = body
            .push(l.label(
                "Your model is ready. Start with a repository and your first conversation.",
                13.0,
                p.accent,
            ))
            .push(
                iced::widget::button(l.label("Set up first session", 13.0, p.text))
                    .on_press(msg(ProfilesMsg::FirstSession)),
            );
    }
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
