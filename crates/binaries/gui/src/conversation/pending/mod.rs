//! Follow-ups the master has not started yet, shown above the composer.
use crate::prelude::*;

use crate::theme::Type;

use client_state::re_exports::SessionId;
use client_state::view::{ItemKind, ItemState, Q};
use iced::Element;
use iced::widget::{column, row};

use crate::app::{App, Message};
use crate::icons::{Icon, icon};
use crate::queue::Shown;
use crate::ui::{Ctx, Spacing};

/// One follow-up waiting to be sent: its text and where it stands.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Waiting {
    pub(crate) text: String,
    pub(crate) state: String,
}

/// The messages and summaries of `session` that are queued or still being sent, oldest first.
pub(crate) fn waiting(app: &App, session: Q<SessionId>) -> Vec<Waiting> {
    let Some(view) = app.model.queue(session) else {
        return Vec::new();
    };
    let asked = app.model.transcript(session).and_then(|view| {
        let choice = client_present::choice_open(view)?;
        let item = view.choices.get(choice)?.question.item;
        Some(Q::new(session.master(), item))
    });
    crate::queue::lanes(view)
        .into_iter()
        .flat_map(|lane| lane.rows)
        .filter_map(|row| {
            if asked.is_some() && row.item == asked {
                return Some(Waiting {
                    text: row.preview,
                    state: client_present::choice_waiting().to_owned(),
                });
            }
            // A summary waits only for the response before it.
            if row.kind == Some(ItemKind::Summarise) && row.shown == Shown::Item(ItemState::Queued)
            {
                return Some(Waiting {
                    text: client_present::summary_waits().to_owned(),
                    state: String::new(),
                });
            }
            if row.kind != Some(ItemKind::Turn) {
                return None;
            }
            let state = match row.shown {
                Shown::Item(ItemState::Queued) => client_present::follow_up_waiting(row.delivery),
                Shown::Sending(state) => client_present::follow_up_sending(state),
                Shown::Item(_) => return None,
            };
            Some(Waiting {
                text: row.preview,
                state: state.headline.into_owned(),
            })
        })
        .collect()
}

/// The lines above the composer; `None` when nothing waits.
pub(super) fn view<'a>(app: &App, l: Ctx, session: Q<SessionId>) -> Option<Element<'a, Message>> {
    let lines = waiting(app, session);
    if lines.is_empty() {
        return None;
    }
    let p = l.pal;
    let mut col = column![].spacing(l.space(Spacing::Xxs));
    for line in lines {
        col = col.push(
            row![
                icon(
                    Icon::Message,
                    l.icon_size(crate::theme::IconSize::Sm),
                    p.muted
                ),
                l.label(line.text, Type::Small, p.text),
                l.label(line.state, Type::Caption, p.muted),
            ]
            .spacing(l.space(Spacing::Sm))
            .align_y(iced::Center),
        );
    }
    Some(col.into())
}
