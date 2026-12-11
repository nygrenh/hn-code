//! The toast stack.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::ui::Spacing;

use iced::widget::{column, container};
use iced::{Element, Fill};

use crate::app::{App, Message};
use crate::ui::{Action, ActionKind, ActionState, Ctx, toast};

use super::{NotifyMsg, Urgency, describe};

/// The toast stack, bottom right; `None` when empty.
pub(crate) fn view(app: &App, l: Ctx) -> Option<Element<'_, Message>> {
    let notifier = &app.notify;
    if notifier.shown().is_empty() {
        return None;
    }
    let cards = notifier.shown().iter().map(|record| {
        let (text, urgency) = describe(&record.note, &app.model);
        let severity = match urgency {
            Urgency::Action => crate::app::Severity::Warning,
            Urgency::Info => crate::app::Severity::Info,
        };
        let wording = client_present::Wording {
            headline: text.into(),
            detail: None,
            next: None,
        };
        let body = toast(
            l,
            severity,
            &wording,
            [
                Action::new(
                    "Open",
                    ActionKind::Secondary,
                    ActionState::Enabled(Message::Notify(NotifyMsg::Open(record.id))),
                ),
                Action::new(
                    "Dismiss",
                    ActionKind::Ghost,
                    ActionState::Enabled(Message::Notify(NotifyMsg::Dismiss(record.id))),
                ),
            ],
        );
        crate::app::layers::item_gate(body, format!("toast:{:?}", record.id))
    });
    Some(
        container(
            crate::ui::Scroll::new(l, column(cards).spacing(Spacing::Xs.pixels()))
                .max_height(100.0),
        )
        .width(Fill)
        .align_x(iced::alignment::Horizontal::Right)
        .padding(Spacing::Xs.pixels())
        .into(),
    )
}
