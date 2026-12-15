//! A unified diff with tinted lines and optional numbers.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{column, container, row, text};
use iced::{Color, Element, Length};

use crate::app::Message;
use crate::diff::{DiffKind, DiffLine, Row, hunks};
use crate::theme::{Radius, Type, alpha};

use super::surface::boxed;
use super::{Action, ActionKind, ActionState, Ctx, MONO, Spacing};

/// Characters a line-number column holds.
const GUTTER_CHARS: usize = 4;

pub(crate) struct DiffView<'a> {
    lines: &'a [DiffLine],
    start: usize,
    numbers: bool,
    limit: Option<(usize, Message)>,
}

impl<'a> DiffView<'a> {
    pub(crate) const fn new(lines: &'a [DiffLine]) -> Self {
        Self {
            lines,
            start: 1,
            numbers: false,
            limit: None,
        }
    }

    /// Numbers lines from `start` on both sides.
    pub(crate) const fn numbered(mut self, start: usize) -> Self {
        self.start = start;
        self.numbers = true;
        self
    }

    /// Shows at most `rows` rows and offers `expand` for the rest.
    pub(crate) fn limit(mut self, rows: usize, expand: Message) -> Self {
        self.limit = Some((rows, expand));
        self
    }

    pub(crate) fn view<'b>(self, ctx: Ctx) -> Element<'b, Message> {
        let p = ctx.pal;
        let mut room = self.limit.as_ref().map_or(usize::MAX, |(rows, _)| *rows);
        let mut hidden = 0;
        let mut body = column![].width(Length::Fill);
        for (index, hunk) in hunks(self.lines, self.start).into_iter().enumerate() {
            if index > 0 && room > 0 {
                body = body.push(line(ctx, "⋯".to_owned(), p.faint, None));
            }
            let shown = hunk.rows.len().min(room);
            hidden += hunk.rows.len() - shown;
            room -= shown;
            for row in hunk.rows.into_iter().take(shown) {
                body = body.push(diff_row(ctx, row, self.numbers));
            }
        }
        let mut col = column![
            boxed(body, p.code_bg, Color::TRANSPARENT, ctx.radius(Radius::Md))
                .padding([ctx.space(Spacing::Sm), 0.0])
                .width(Length::Fill)
        ]
        .spacing(ctx.space(Spacing::Xs));
        if let Some((_, expand)) = self.limit.filter(|_| hidden > 0) {
            col = col.push(
                Action::new(
                    format!("Show {hidden} more lines"),
                    ActionKind::Ghost,
                    ActionState::Enabled(expand),
                )
                .view(ctx),
            );
        }
        col.into()
    }
}

fn diff_row<'a>(ctx: Ctx, row: Row<'_>, numbers: bool) -> Element<'a, Message> {
    let p = ctx.pal;
    let (sign, color, fill) = match row.kind {
        DiffKind::Ctx => (' ', p.muted, None),
        DiffKind::Add => ('+', p.text, Some(p.green)),
        DiffKind::Del => ('−', p.text, Some(p.red)),
    };
    let wash = fill.map(|c| alpha(c, if p.dark { 0.13 } else { 0.11 }));
    let mut shown = String::new();
    if numbers {
        let number = |n: Option<usize>| n.map_or_else(String::new, |n| n.to_string());
        let width = GUTTER_CHARS;
        shown = format!("{:>width$} {:>width$}  ", number(row.old), number(row.new));
    }
    shown.push(sign);
    shown.push_str("  ");
    shown.push_str(row.text);
    line(ctx, shown, color, wash)
}

fn line<'a>(ctx: Ctx, shown: String, color: Color, fill: Option<Color>) -> Element<'a, Message> {
    container(
        text(shown)
            .font(MONO)
            .size(ctx.text_size(Type::Code))
            .line_height(Type::Code.style().line)
            .color(color)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .padding([0.0, ctx.space(Spacing::Md)])
    .clip(true)
    .style(move |_| container::Style {
        background: fill.map(Into::into),
        ..container::Style::default()
    })
    .into()
}
