//! Building blocks of a wizard body: stepper, labelled field, choice card, review section.
use crate::prelude::*;

use crate::theme::Extent;

use crate::theme::{Radius, Type};

use crate::ui::Spacing;

use iced::widget::{Space, column, container, row};
use iced::{Element, Fill};

use crate::app::Message;
use crate::theme;
use crate::ui::{
    Action, ActionBar, ActionKind, ActionState, Choice, Ctx, Line, MEDIUM, SEMIBOLD, choice,
};

/// "Step N of M · Title" with a bar of one segment per step.
pub(crate) fn stepper<'a, M: 'a>(
    l: Ctx,
    titles: &[&'static str],
    current: usize,
) -> Element<'a, M> {
    let p = l.pal;
    let total = titles.len();
    let title = titles.get(current).copied().unwrap_or_default();
    let mut bar = row![].spacing(l.space(Spacing::Sm));
    for index in 0..total {
        let color = if index <= current { p.accent } else { p.border };
        bar = bar.push(
            container(Space::new())
                .width(Fill)
                .height(l.space(Spacing::Xs))
                .style(theme::pill(color, l.radius(Radius::Xs))),
        );
    }
    column![
        l.label(
            format!("Step {} of {total} · {title}", current + 1),
            Type::Small,
            p.muted
        )
        .font(MEDIUM),
        bar
    ]
    .spacing(l.space(Spacing::Sm))
    .into()
}

/// A field with a persistent label, optional help and an inline error below.
pub(crate) fn field<'a, M: 'a>(
    l: Ctx,
    label: impl Into<String>,
    help: Option<impl Into<String>>,
    error: Option<String>,
    input: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    let p = l.pal;
    let mut col = column![l.label(label.into(), Type::Small, p.text).font(MEDIUM)]
        .spacing(l.space(Spacing::Sm));
    if let Some(help) = help {
        col = col.push(l.label(help.into(), Type::Caption, p.muted));
    }
    col = col.push(input);
    if let Some(error) = error {
        col = col.push(l.label(error, Type::Small, p.red));
    }
    col.into()
}

/// A choice that includes a short explanation of its effect.
pub(crate) fn choice_card<'a>(
    ctx: Ctx,
    title: impl Into<String>,
    detail: impl Into<String>,
    selected: bool,
    on_press: Message,
) -> Element<'a, Message> {
    choice(
        ctx,
        [Choice::new(title, ActionState::Enabled(on_press)).detail(detail)],
        selected.then_some(0),
    )
}

/// A review block: a heading, its choices and an Edit button.
pub(crate) fn review_section<'a>(
    l: Ctx,
    title: impl Into<String>,
    lines: &[(&'a str, String)],
    edit: Message,
) -> Element<'a, Message> {
    let p = l.pal;
    let mut col = column![].spacing(l.space(Spacing::Xxs));
    for (name, value) in lines {
        col = col.push(
            row![
                l.label(*name, Type::Small, p.muted)
                    .width(l.extent(Extent::Label)),
                l.label(value.clone(), Type::Small, p.text),
            ]
            .spacing(l.space(Spacing::Md)),
        );
    }
    let edit = Action::new("Edit", ActionKind::Ghost, ActionState::Enabled(edit));
    container(
        column![
            ActionBar::new(l, Line::new(l, title).font(SEMIBOLD), [edit]),
            col
        ]
        .spacing(l.space(Spacing::Sm)),
    )
    .padding(l.space(Spacing::Md))
    .width(Fill)
    .style(theme::bordered(p, p.raised, l.radius(Radius::Md)))
    .into()
}

/// A compact option that exposes its selected state as a shared action.
pub(crate) fn choice_chip<'a>(
    ctx: Ctx,
    label: String,
    selected: bool,
    on_press: Message,
) -> Element<'a, Message> {
    Action::new(label, ActionKind::Secondary, ActionState::Enabled(on_press))
        .selected(selected)
        .view(ctx)
}
