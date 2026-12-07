//! Building blocks of a wizard body: stepper, labelled field, choice card, review section.
use crate::prelude::*;

use iced::widget::{Space, button, column, container, row};
use iced::{Center, Element, Fill};

use crate::theme;
use crate::ui::{Look, MEDIUM, SEMIBOLD};

use super::focus_card;

/// "Step N of M · Title" with a bar of one segment per step.
pub(crate) fn stepper<'a, M: 'a>(
    l: Look,
    titles: &[&'static str],
    current: usize,
) -> Element<'a, M> {
    let p = l.pal;
    let total = titles.len();
    let title = titles.get(current).copied().unwrap_or_default();
    let mut bar = row![].spacing(4);
    for index in 0..total {
        let color = if index <= current { p.accent } else { p.border };
        bar = bar.push(
            container(Space::new())
                .width(Fill)
                .height(3)
                .style(theme::pill(color, 2.0)),
        );
    }
    column![
        l.label(
            format!("Step {} of {total} · {title}", current + 1),
            12.0,
            p.muted
        )
        .font(MEDIUM),
        bar
    ]
    .spacing(6)
    .into()
}

/// A field with a persistent label, optional help and an inline error below.
pub(crate) fn field<'a, M: 'a>(
    l: Look,
    label: impl Into<String>,
    help: Option<impl Into<String>>,
    error: Option<String>,
    input: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    let p = l.pal;
    let mut col = column![l.label(label.into(), 12.5, p.text).font(MEDIUM)].spacing(4);
    if let Some(help) = help {
        col = col.push(l.label(help.into(), 11.5, p.muted));
    }
    col = col.push(input);
    if let Some(error) = error {
        col = col.push(l.label(error, 12.0, p.red));
    }
    col.into()
}

/// A selectable card with a one-line explanation.
pub(crate) fn choice_card<'a, M: Clone + 'a>(
    l: Look,
    title: impl Into<String>,
    detail: impl Into<String>,
    selected: bool,
    on_press: M,
) -> Element<'a, M> {
    let p = l.pal;
    let mark = if selected { "●" } else { "○" };
    let body = column![
        row![
            l.label(mark, 13.0, if selected { p.accent } else { p.faint }),
            l.label(title.into(), 13.5, p.text).font(SEMIBOLD),
        ]
        .spacing(8)
        .align_y(Center),
        l.label(detail.into(), 12.0, p.muted),
    ]
    .spacing(3);
    let (border, bg, width) = if selected {
        (p.accent, theme::alpha(p.accent, 0.12), 2.0)
    } else {
        (p.border, p.raised, 1.0)
    };
    let card = button(body)
        .width(Fill)
        .padding([10, 14])
        .style(move |_, _| button::Style {
            background: Some(bg.into()),
            text_color: p.text,
            border: iced::Border {
                color: border,
                width,
                radius: theme::R_MD.into(),
            },
            ..Default::default()
        })
        .on_press(on_press.clone());
    focus_card(card, on_press, p.text).into()
}

/// A review block: a heading, its choices and an Edit button.
pub(crate) fn review_section<'a, M: Clone + 'a>(
    l: Look,
    title: impl iced::widget::text::IntoFragment<'a>,
    lines: &[(&'a str, String)],
    edit: M,
) -> Element<'a, M> {
    let p = l.pal;
    let mut col = column![].spacing(3);
    for (name, value) in lines {
        col = col.push(
            row![
                l.label(*name, 12.0, p.muted).width(130),
                l.label(value.clone(), 12.5, p.text),
            ]
            .spacing(8),
        );
    }
    let edit = button(l.label("Edit", 12.0, p.accent))
        .padding([2, 8])
        .style(theme::ghost(p, false, theme::R_SM))
        .on_press(edit);
    container(
        column![
            row![
                l.label(title, 13.0, p.text).font(SEMIBOLD),
                Space::new().width(Fill),
                edit
            ]
            .align_y(Center),
            col
        ]
        .spacing(6),
    )
    .padding(12)
    .width(Fill)
    .style(theme::bordered(p, p.raised, theme::R_MD))
    .into()
}

/// A compact selectable chip: a selected one has an accent border and tint.
pub(crate) fn choice_chip<'a, M: Clone + 'a>(
    l: Look,
    label: String,
    selected: bool,
    on_press: M,
) -> Element<'a, M> {
    let p = l.pal;
    let (border, bg, width) = if selected {
        (p.accent, theme::alpha(p.accent, 0.14), 2.0)
    } else {
        (p.border, p.raised, 1.0)
    };
    let chip = button(l.label(label, 12.5, p.text))
        .padding([6, 12])
        .style(move |_, _| button::Style {
            background: Some(bg.into()),
            text_color: p.text,
            border: iced::Border {
                color: border,
                width,
                radius: theme::R_MD.into(),
            },
            ..Default::default()
        })
        .on_press(on_press.clone());
    focus_card(chip, on_press, p.text).into()
}
