//! Field and card variants that own their text, for copy built per frame.
use crate::prelude::*;

use iced::widget::{button, column, row};
use iced::{Center, Element, Fill};

use crate::theme;
use crate::ui::{Look, MEDIUM, SEMIBOLD};

/// A field with a persistent label, optional help and an inline error.
pub(super) fn labelled<'a, M: 'a>(
    l: Look,
    label: &str,
    help: Option<String>,
    error: Option<String>,
    body: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    let p = l.pal;
    let mut col = column![l.label(label.to_owned(), 12.5, p.text).font(MEDIUM)].spacing(4);
    if let Some(help) = help {
        col = col.push(l.label(help, 11.5, p.muted));
    }
    col = col.push(body);
    if let Some(error) = error {
        col = col.push(l.label(error, 12.0, p.red));
    }
    col.into()
}

/// A selectable card with a one-line explanation.
pub(super) fn card<'a, M: Clone + 'a>(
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
    let border = if selected { p.accent } else { p.border };
    button(body)
        .width(Fill)
        .padding([10, 14])
        .style(move |_, _| button::Style {
            background: Some(p.raised.into()),
            text_color: p.text,
            border: iced::Border {
                color: border,
                width: 1.0,
                radius: theme::R_MD.into(),
            },
            ..Default::default()
        })
        .on_press(on_press)
        .into()
}
