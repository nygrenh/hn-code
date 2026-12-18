//! Attributed wording and actions for messages inside a surface.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::Wording;
use iced::Element;

use crate::app::{Message, Severity};
use crate::icons::Icon;

use super::super::{Action, ActionKind, ActionState, Ctx, Problem, Tip};

pub(crate) fn notice<'a>(
    ctx: Ctx,
    severity: Severity,
    wording: &Wording,
    actions: impl IntoIterator<Item = Action>,
) -> Element<'a, Message> {
    view(ctx, severity, wording, actions, false)
}

pub(crate) fn toast<'a>(
    ctx: Ctx,
    severity: Severity,
    wording: &Wording,
    actions: impl IntoIterator<Item = Action>,
) -> Element<'a, Message> {
    view(ctx, severity, wording, actions, true)
}

fn view<'a>(
    ctx: Ctx,
    severity: Severity,
    wording: &Wording,
    actions: impl IntoIterator<Item = Action>,
    small: bool,
) -> Element<'a, Message> {
    let headline = wording.headline.to_string();
    let mut actions: Vec<Action> = actions.into_iter().collect();
    let mut problem = Problem::new(severity, headline.clone());
    if let Some(detail) = &wording.detail {
        // Copy is for technical text, so only cards with detail get it.
        actions.push(Action::new(
            "Copy",
            ActionKind::Ghost,
            ActionState::Enabled(Message::CopyText(format!("{headline}\n{detail}").into())),
        ));
        problem = problem.body(detail.to_string());
    }
    problem = problem.actions(actions);
    if small {
        problem = problem.dense();
    }
    problem.view(ctx)
}

/// The ✕ that closes a card.
pub(crate) fn dismiss_action(message: Message) -> Action {
    Action::icon_only(
        Icon::X,
        Tip::new("Dismiss"),
        ActionKind::Ghost,
        ActionState::Enabled(message),
    )
}
