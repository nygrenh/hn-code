//! A unified diff with tinted lines and optional numbers.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::{ChangeLine, ChangeMark};
use iced::widget::{Column, column, container, row, text};
use iced::{Color, Element, Length};

use crate::app::Message;
use crate::diff::{DiffKind, DiffLine, Row, hunks};
use crate::theme::{Radius, Type, alpha};

use super::surface::boxed;
use super::{Action, ActionKind, ActionState, Ctx, MONO, Spacing};

/// Characters a line-number column holds.
const GUTTER_CHARS: usize = 4;
/// Characters of a wrapped line shown while the view is limited.
const PREVIEW_CHARS: usize = 200;

enum Source<'a> {
    /// Lines whose place in the file is a guess.
    Lines { lines: &'a [DiffLine], start: usize },
    /// A stored change with real line numbers; its long lines wrap.
    Change(&'a [ChangeLine]),
}

pub(crate) struct DiffView<'a> {
    source: Source<'a>,
    numbers: bool,
    limit: Option<(usize, Message)>,
}

impl<'a> DiffView<'a> {
    pub(crate) const fn new(lines: &'a [DiffLine]) -> Self {
        Self {
            source: Source::Lines { lines, start: 1 },
            numbers: false,
            limit: None,
        }
    }

    /// The diff an approval shows: nothing of a line is out of sight.
    pub(crate) const fn of_change(lines: &'a [ChangeLine]) -> Self {
        Self {
            source: Source::Change(lines),
            numbers: true,
            limit: None,
        }
    }

    /// Numbers lines from `first` on both sides.
    pub(crate) const fn numbered(mut self, first: usize) -> Self {
        if let Source::Lines { start, .. } = &mut self.source {
            *start = first;
        }
        self.numbers = true;
        self
    }

    /// Shows at most `rows` rows and offers `expand` for the rest.
    pub(crate) fn limit(mut self, rows: usize, expand: Message) -> Self {
        self.limit = Some((rows, expand));
        self
    }

    pub(crate) fn view<'b>(self, ctx: Ctx) -> Element<'b, Message> {
        let room = self.limit.as_ref().map_or(usize::MAX, |(rows, _)| *rows);
        let (body, rest) = match self.source {
            Source::Lines { lines, start } => guessed(ctx, lines, start, self.numbers, room),
            Source::Change(lines) => stored(ctx, lines, room, self.limit.is_some()),
        };
        let mut col = column![
            boxed(
                body,
                ctx.pal.code_bg,
                Color::TRANSPARENT,
                ctx.radius(Radius::Md)
            )
            .padding([ctx.space(Spacing::Sm), 0.0])
            .width(Length::Fill)
        ]
        .spacing(ctx.space(Spacing::Xs));
        let label = match rest {
            Rest::None => return col.into(),
            Rest::Lines(1) => "Show 1 more line".to_owned(),
            Rest::Lines(hidden) => format!("Show {hidden} more lines"),
            Rest::Ends => "Show long lines in full".to_owned(),
        };
        if let Some((_, expand)) = self.limit {
            col = col.push(
                Action::new(label, ActionKind::Ghost, ActionState::Enabled(expand)).view(ctx),
            );
        }
        col.into()
    }
}

/// What a limited view leaves out.
enum Rest {
    None,
    Lines(usize),
    /// Only the ends of long lines.
    Ends,
}

fn guessed<'a>(
    ctx: Ctx,
    lines: &[DiffLine],
    start: usize,
    numbers: bool,
    mut room: usize,
) -> (Column<'a, Message>, Rest) {
    let mut hidden = 0;
    let mut body = column![].width(Length::Fill);
    for (index, hunk) in hunks(lines, start).into_iter().enumerate() {
        if index > 0 && room > 0 {
            body = body.push(line(ctx, "⋯".to_owned(), ctx.pal.faint, None));
        }
        let shown = hunk.rows.len().min(room);
        hidden += hunk.rows.len() - shown;
        room -= shown;
        for row in hunk.rows.into_iter().take(shown) {
            body = body.push(diff_row(ctx, row, numbers));
        }
    }
    let rest = if hidden > 0 {
        Rest::Lines(hidden)
    } else {
        Rest::None
    };
    (body, rest)
}

fn stored<'a>(
    ctx: Ctx,
    lines: &[ChangeLine],
    room: usize,
    limited: bool,
) -> (Column<'a, Message>, Rest) {
    let shown = lines.get(..lines.len().min(room)).unwrap_or_default();
    crate::perf::count(|c| c.diff_rows += shown.len() as u64);
    let last = shown.iter().map(|line| line.number).max().unwrap_or(0);
    let digits = last.to_string().len();
    let mut cut = false;
    let mut body = column![].width(Length::Fill);
    for line in shown {
        let end = limited
            .then(|| line.text.char_indices().nth(PREVIEW_CHARS))
            .flatten();
        let text = match end {
            Some((end, _)) => {
                cut = true;
                format!("{}…", line.text.get(..end).unwrap_or_default())
            }
            None => line.text.clone(),
        };
        body = body.push(change_row(ctx, line.mark, line.number, text, digits));
    }
    let hidden = lines
        .get(shown.len()..)
        .unwrap_or_default()
        .iter()
        .filter(|line| line.mark != ChangeMark::Gap)
        .count();
    let rest = match (hidden, cut) {
        (0, false) => Rest::None,
        (0, true) => Rest::Ends,
        (hidden, _) => Rest::Lines(hidden),
    };
    (body, rest)
}

/// The number and sign beside a line that wraps under itself.
fn change_row<'a>(
    ctx: Ctx,
    mark: ChangeMark,
    number: u32,
    shown: String,
    digits: usize,
) -> Element<'a, Message> {
    let p = ctx.pal;
    let kind = match mark {
        ChangeMark::Gap => {
            let gap = format!("{:>digits$}", "⋯");
            return line(ctx, gap, p.faint, None);
        }
        ChangeMark::Same => DiffKind::Ctx,
        ChangeMark::Added => DiffKind::Add,
        ChangeMark::Removed => DiffKind::Del,
    };
    let (sign, color, fill) = look(ctx, kind);
    let gutter = code(ctx, format!("{number:>digits$} {sign} "), color);
    let text = code(ctx, shown, color)
        .width(Length::Fill)
        .wrapping(text::Wrapping::WordOrGlyph);
    tinted(ctx, row![gutter, text].into(), fill)
}

/// The sign, text colour and wash of a line.
fn look(ctx: Ctx, kind: DiffKind) -> (char, Color, Option<Color>) {
    let p = ctx.pal;
    let (sign, color, fill) = match kind {
        DiffKind::Ctx => (' ', p.muted, None),
        DiffKind::Add => ('+', p.text, Some(p.green)),
        DiffKind::Del => ('−', p.text, Some(p.red)),
    };
    let wash = fill.map(|c| alpha(c, if p.dark { 0.13 } else { 0.11 }));
    (sign, color, wash)
}

fn diff_row<'a>(ctx: Ctx, row: Row<'_>, numbers: bool) -> Element<'a, Message> {
    let (sign, color, wash) = look(ctx, row.kind);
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
    let text = code(ctx, shown, color).wrapping(text::Wrapping::None);
    tinted(ctx, text.into(), fill)
}

fn code<'a>(ctx: Ctx, shown: String, color: Color) -> text::Text<'a> {
    text(shown)
        .font(MONO)
        .size(ctx.text_size(Type::Code))
        .line_height(Type::Code.style().line)
        .color(color)
}

fn tinted(ctx: Ctx, content: Element<'_, Message>, fill: Option<Color>) -> Element<'_, Message> {
    container(content)
        .width(Length::Fill)
        .padding([0.0, ctx.space(Spacing::Md)])
        .clip(true)
        .style(move |_| container::Style {
            background: fill.map(Into::into),
            ..container::Style::default()
        })
        .into()
}
