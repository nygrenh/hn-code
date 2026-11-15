//! The Activity pane: approvals waiting on any master.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{AttentionEntry, AttentionState};
use iced::widget::{Space, button, column, container, row, scrollable, text};
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::icons::{Icon, icon};
use crate::theme;
use crate::ui::{Look, MEDIUM, MONO};

fn entry<'a>(app: &'a App, l: Look, e: &'a AttentionEntry) -> Option<Element<'a, Message>> {
    let p = l.pal;
    let AttentionState::AwaitingApproval {
        tool, args_preview, ..
    } = &e.state
    else {
        return None;
    };
    let title = app
        .model
        .row(e.session)
        .map(|r| r.title.as_str())
        .filter(|t| !t.is_empty())
        .unwrap_or("Untitled session");
    let body = column![
        row![
            icon(Icon::Alert, 13.0, p.amber),
            l.label(tool.as_str(), 13.0, p.text).font(MEDIUM),
            Space::new().width(Fill),
            l.label(title, 12.0, p.muted),
        ]
        .spacing(8)
        .align_y(Center),
        text(args_preview.as_str())
            .font(MONO)
            .size(l.code(11.5))
            .color(p.faint)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(4);
    Some(
        button(body)
            .width(Fill)
            .padding([8, 10])
            .style(theme::ghost(p, false, theme::R_MD))
            .on_press(Message::SelectSession(e.session))
            .into(),
    )
}

/// The pane body.
pub(crate) fn activity<'a>(app: &'a App, l: Look) -> Element<'a, Message> {
    let p = l.pal;
    if app.model.awaiting.is_empty() {
        return container(l.label("Nothing needs your attention.", 13.0, p.faint))
            .center(Fill)
            .into();
    }
    let rows = app.model.awaiting.iter().filter_map(|e| entry(app, l, e));
    scrollable(column(rows).spacing(4).padding(10))
        .style(theme::scrollbar(p))
        .height(Fill)
        .into()
}
