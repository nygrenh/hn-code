//! The toast stack.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::Element;

use crate::app::{App, Message};
use crate::ui::{Action, ActionKind, ActionState, Ctx, toast};

use super::{NotifyMsg, Urgency, describe};

/// The toast cards, oldest first, the undo card last.
pub(crate) fn view(app: &App, l: Ctx) -> Vec<Element<'_, Message>> {
    let notifier = &app.notify;
    let undo = app.undo.as_ref().filter(|undo| undo.active(l.now));
    let undo_card = undo.map(|undo| {
        let wording = client_present::Wording {
            headline: undo.label.clone().into(),
            detail: None,
            next: None,
        };
        let body = toast(
            l,
            crate::app::Severity::Info,
            &wording,
            [Action::new(
                "Undo",
                ActionKind::Secondary,
                ActionState::Enabled(Message::Undo(undo.token)),
            )],
        );
        crate::app::layers::item_gate(body, format!("undo:{:?}", undo.token))
    });
    let cards = notifier.shown().iter().map(|record| {
        let (text, urgency) = describe(&record.note, &app.model);
        let severity = match urgency {
            Urgency::Action => crate::app::Severity::Warning,
            Urgency::Info => crate::app::Severity::Info,
        };
        let text = if record.count > 1 {
            format!("{text} ×{}", record.count)
        } else {
            text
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
                crate::ui::dismiss_action(Message::Notify(NotifyMsg::Dismiss(record.id))),
            ],
        );
        crate::app::layers::item_gate(body, format!("toast:{:?}", record.id))
    });
    cards.chain(undo_card).collect()
}
