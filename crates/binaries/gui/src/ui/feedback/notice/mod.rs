//! Attributed wording and actions for messages inside a surface.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::Wording;
use iced::Element;

use crate::app::{Message, Severity};

use super::super::{Action, ActionKind, ActionState, Ctx, Problem};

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
    let copy = wording.detail.as_ref().map_or_else(
        || headline.clone(),
        |detail| format!("{headline}\n{detail}"),
    );
    let actions = actions.into_iter().chain(std::iter::once(Action::new(
        "Copy",
        ActionKind::Ghost,
        ActionState::Enabled(Message::CopyText(copy.into())),
    )));
    let mut problem = Problem::new(severity, headline).actions(actions);
    if let Some(detail) = &wording.detail {
        problem = problem.body(detail.to_string());
    }
    if small {
        problem = problem.dense();
    }
    problem.view(ctx)
}
