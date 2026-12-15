//! The conflict banner: held changes with Rebase and Discard.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::IconSize;

use crate::theme::{Radius, Type};

use crate::ui::Spacing;

use client_state::view::{ConflictResolution, IntentFailure, QueueView};
use iced::widget::{column, container, row};
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::icons::{Icon, icon};
use crate::theme;
use crate::ui::{Action, ActionBar, ActionKind, ActionState, Ctx, Line, MEDIUM};

use super::super::{QueueMsg, conflicts};
use super::{msg, one_line};

/// Held changes with Rebase and Discard.
pub(super) fn banner<'a>(
    app: &'a App,
    l: Ctx,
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
            icon(Icon::Alert, l.icon_size(IconSize::Sm), p.amber),
            l.label("A newer edit changed these items", Type::Small, p.amber)
                .font(MEDIUM),
        ]
        .spacing(l.space(Spacing::Sm))
        .align_y(Center)
    ]
    .spacing(l.space(Spacing::Sm));
    for c in held {
        let resolve = |resolution| {
            ActionState::Enabled(msg(QueueMsg::Resolve {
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
        let row = column![
            ActionBar::new(
                l,
                Line::new(l, one_line(c.preview)),
                [
                    Action::new(
                        "Rebase",
                        ActionKind::Primary,
                        resolve(ConflictResolution::Rebase)
                    ),
                    Action::new(
                        "Discard",
                        ActionKind::Secondary,
                        resolve(ConflictResolution::Discard)
                    ),
                ]
            ),
            crate::ui::para(l, reason, Type::Caption, p.muted),
        ]
        .spacing(l.space(Spacing::Xxs));
        rows = rows.push(crate::app::layers::item_gate(
            row.into(),
            format!("queue-conflict:{master}:{:?}", c.intent),
        ));
    }
    Some(
        container(rows)
            .padding([l.space(Spacing::Md), l.space(Spacing::Md)])
            .width(Fill)
            .style(theme::bordered(
                p,
                theme::alpha(p.amber, 0.12),
                l.radius(Radius::Md),
            ))
            .into(),
    )
}
