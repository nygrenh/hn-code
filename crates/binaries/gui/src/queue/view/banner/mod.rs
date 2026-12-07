//! The conflict banner: held changes with Rebase and Discard.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{ConflictResolution, IntentFailure, QueueView};
use iced::widget::{column, container, row};
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::icons::{Icon, icon};
use crate::theme;
use crate::ui::{Look, MEDIUM};

use super::super::{QueueMsg, conflicts};
use super::{msg, one_line, text_btn};

/// Held changes with Rebase and Discard.
pub(super) fn banner<'a>(
    app: &'a App,
    l: Look,
    view: &'a QueueView,
) -> Option<Element<'a, Message>> {
    let p = l.pal;
    let held = conflicts(view);
    if held.is_empty() {
        return None;
    }
    let master = view.session.master();
    let mut rows = column![
        row![
            icon(Icon::Alert, 13.0, p.amber),
            l.label("A newer edit changed these items", 12.5, p.amber)
                .font(MEDIUM),
        ]
        .spacing(6)
        .align_y(Center)
    ]
    .spacing(6);
    for c in held {
        let resolve = |resolution| {
            Some(msg(QueueMsg::Resolve {
                master,
                intent: c.intent,
                resolution,
            }))
        };
        let reason = app
            .model
            .snapshot
            .master(master)
            .and_then(|snapshot| snapshot.outbox().iter().find(|row| row.intent == c.intent))
            .and_then(|row| row.conflict.clone())
            .map_or_else(
                || "The item changed before this update was applied".into(),
                |failure| crate::errors::human_failure(&IntentFailure::Conflict(failure)),
            );
        rows = rows.push(
            row![
                column![
                    l.label(one_line(c.preview), 12.5, p.text),
                    l.label(reason, 11.5, p.muted),
                ]
                .spacing(2)
                .width(Fill),
                text_btn(l, "Rebase", p.text, resolve(ConflictResolution::Rebase)),
                text_btn(l, "Discard", p.muted, resolve(ConflictResolution::Discard)),
            ]
            .spacing(6)
            .align_y(Center),
        );
    }
    Some(
        container(rows)
            .padding([8, 10])
            .width(Fill)
            .style(theme::bordered(p, theme::alpha(p.amber, 0.12), theme::R_MD))
            .into(),
    )
}
