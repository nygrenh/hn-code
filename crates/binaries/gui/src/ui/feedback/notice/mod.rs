//! Attributed wording and actions for messages inside a surface.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::Wording;
use iced::widget::{column, container};
use iced::{Element, Length};

use crate::app::{Message, Severity};

use super::super::{Action, ActionBar, ActionKind, ActionState, Ctx, Line, MEDIUM, Spacing, para};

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
    let pal = ctx.pal;
    let (label, accent) = match severity {
        Severity::Info => ("Information", pal.accent),
        Severity::Warning => ("Warning", pal.amber),
        Severity::Error => ("Error", pal.red),
    };
    let headline = wording.headline.to_string();
    let mut body = column![para(ctx, format!("{label} · {headline}"), 13.0, pal.text).font(MEDIUM)]
        .spacing(Spacing::Xs.pixels());
    if let Some(detail) = &wording.detail {
        body = body.push(para(ctx, detail.to_string(), 12.0, pal.muted));
    }
    let copy = wording.detail.as_ref().map_or_else(
        || headline.clone(),
        |detail| format!("{headline}\n{detail}"),
    );
    let actions = actions.into_iter().chain(std::iter::once(Action::new(
        "Copy",
        ActionKind::Ghost,
        ActionState::Enabled(Message::CopyText(copy)),
    )));
    body = body.push(ActionBar::new(ctx, Line::new(ctx, ""), actions));
    let padding = if small { Spacing::Sm } else { Spacing::Md };
    container(body)
        .padding(padding.pixels())
        .width(Length::Fill)
        .style(move |_| iced::widget::container::Style {
            background: Some(pal.raised.into()),
            border: iced::Border {
                color: accent,
                width: 1.0,
                radius: crate::theme::R_SM.into(),
            },
            ..iced::widget::container::Style::default()
        })
        .into()
}
