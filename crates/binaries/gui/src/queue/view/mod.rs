//! The queue pane body: the conflict banner over the lanes.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::Type;

use crate::ui::Spacing;

use client_state::view::Fetch;
use iced::widget::{column, container};
use iced::{Element, Fill};

use crate::app::{App, Message};
use crate::ui::{Action, ActionKind, ActionState, Ctx, EmptyState, Scroll};

use super::{QueueMsg, sections};

mod banner;
mod lane;

fn msg(m: QueueMsg) -> Message {
    Message::Queue(m)
}

fn empty<'a>(l: Ctx, text: impl iced::widget::text::IntoFragment<'a>) -> Element<'a, Message> {
    container(l.label(text, Type::Body, l.pal.faint))
        .center(Fill)
        .into()
}

/// The pane body for the selected session.
pub(crate) fn view<'a>(app: &'a App, l: Ctx) -> Element<'a, Message> {
    let Some(session) = app.active else {
        return empty(l, "Select a session to see its queue.");
    };
    if app.sink.is_none() {
        return empty(l, "The queue is available when hn-code is connected.");
    }
    let remote = app.model.snapshot.queue_remote(session);
    let ordinary_input = app.layers.inline().is_none();
    let retry = msg(QueueMsg::Refresh);
    let view = app.model.queue(session).filter(|view| view.loaded);
    let content = view.and_then(|view| {
        let banner = banner::banner(app, l, view)
            .map(|banner| crate::app::layers::gate(banner, ordinary_input));
        let shown = sections(view);
        if banner.is_none() && shown.is_empty() {
            return None;
        }
        let rows = shown
            .into_iter()
            .map(|section| lane::section_view(app, l, session, section));
        Some(
            column![banner]
                .extend(rows)
                .spacing(l.space(Spacing::Md))
                .into(),
        )
    });
    let problem = app
        .queue
        .problem
        .as_ref()
        .filter(|problem| ordinary_input && problem.session == session)
        .map(|problem| {
            crate::ui::notice(
                l,
                crate::app::Severity::Warning,
                &client_present::Wording::label(problem.title)
                    .with_detail(problem.error.to_string()),
                problem.retry.then(|| {
                    Action::new(
                        "Try again",
                        ActionKind::Secondary,
                        ActionState::Enabled(retry.clone()),
                    )
                }),
            )
        });
    let body = if ordinary_input
        && app.queue.refused == Some(session)
        && !matches!(remote.fetch, Fetch::Failed(_))
    {
        column![problem, content]
            .spacing(l.space(Spacing::Md))
            .into()
    } else if ordinary_input {
        let empty = client_present::Wording::label(if view.is_none() {
            "Waiting for the queue"
        } else {
            "Nothing queued"
        });
        column![
            problem,
            EmptyState::of(&remote, empty, retry).view(l, content)
        ]
        .spacing(l.space(Spacing::Md))
        .into()
    } else {
        content.unwrap_or_else(|| iced::widget::Space::new().into())
    };
    Scroll::new(l, container(body).padding(l.space(Spacing::Md)))
        .height(Fill)
        .into()
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
