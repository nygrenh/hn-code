//! The toast stack.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{Space, button, column, container, row};
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::icons::{Icon, icon};
use crate::theme;
use crate::ui::{Look, MEDIUM};

use super::{NotifyMsg, Urgency, describe};

/// The toast stack, bottom right; `None` when empty.
pub(crate) fn view(app: &App, l: Look) -> Option<Element<'_, Message>> {
    let p = l.pal;
    let notifier = &app.notify;
    if notifier.shown().is_empty() {
        return None;
    }
    let cards = notifier.shown().iter().map(|t| {
        let (text, urgency) = describe(&t.note, &app.model);
        let tone = match urgency {
            Urgency::Action => p.amber,
            Urgency::Info => p.accent,
        };
        let open = button(
            row![
                icon(Icon::Alert, 14.0, tone),
                l.label(text, 12.5, p.text).font(MEDIUM)
            ]
            .spacing(8)
            .align_y(Center),
        )
        .padding([4, 6])
        .style(theme::ghost(p, false, theme::R_SM))
        .on_press(Message::Notify(NotifyMsg::Open(t.id)));
        let close = l.icon_btn(
            Icon::X,
            12.0,
            false,
            Message::Notify(NotifyMsg::Dismiss(t.id)),
        );
        container(row![open, Space::new().width(Fill), close].align_y(Center))
            .width(340)
            .padding([6, 8])
            .style(theme::bordered(p, p.raised, 10.0))
            .into()
    });
    Some(
        container(column(cards).spacing(8))
            .width(Fill)
            .height(Fill)
            .align_x(iced::alignment::Horizontal::Right)
            .align_y(iced::alignment::Vertical::Bottom)
            .padding([48, 20])
            .into(),
    )
}
