//! Block Markdown for transcript text.
use crate::prelude::*;

use iced::alignment::Horizontal;
use iced::widget::text::{LineHeight, Span};
use iced::widget::{column, container, rich_text, row, span};
use iced::{Color, Element, Font, Length, border};

use crate::app::Message;
use crate::theme::{self, Extent, HAIRLINE, Radius, Type};

use super::{CodeBlock, Ctx, MONO, SEMIBOLD, Spacing};
use parse::{Block, Run};

pub(crate) use link::openable;

mod link;
mod parse;
mod table;

struct View<'k> {
    ctx: Ctx,
    /// Distinguishes this text's code copy actions from others.
    key: &'k str,
    size: Type,
    codes: usize,
    /// Fill the width, or only what the text needs.
    width: Length,
}

impl View<'_> {
    fn blocks(
        &mut self,
        blocks: Vec<Block>,
        color: Color,
        gap: Spacing,
    ) -> Element<'static, Message> {
        let blocks: Vec<_> = blocks
            .into_iter()
            .map(|block| self.block(block, color))
            .collect();
        column(blocks)
            .spacing(self.ctx.space(gap))
            .width(self.width)
            .into()
    }

    fn block(&mut self, block: Block, color: Color) -> Element<'static, Message> {
        let p = self.ctx.pal;
        match block {
            Block::Paragraph(runs) => rich(
                self.ctx,
                runs,
                self.size,
                color,
                Font::DEFAULT,
                (Horizontal::Left, self.width),
            ),
            Block::Heading(level, runs) => {
                let size = match level {
                    1 => Type::Title,
                    2 => Type::Heading,
                    3 => Type::Subhead,
                    _ => self.size,
                };
                rich(
                    self.ctx,
                    runs,
                    size,
                    color,
                    SEMIBOLD,
                    (Horizontal::Left, self.width),
                )
            }
            Block::Code { language, code } => {
                self.codes += 1;
                CodeBlock::new(self.ctx, code, format!("{}:{}", self.key, self.codes))
                    .language(language)
                    .into()
            }
            Block::Quote(blocks) => {
                let bar = self.ctx.space(Spacing::Xs);
                row![
                    container(column![])
                        .width(bar)
                        .height(Length::Fill)
                        .style(theme::pill(p.border_strong, bar)),
                    self.blocks(blocks, p.muted, Spacing::Md),
                ]
                .spacing(self.ctx.space(Spacing::Md))
                .height(Length::Shrink)
                .into()
            }
            Block::List { start, items } => {
                let last = start.map_or(0, |s| s.saturating_add(items.len() as u64));
                // Room for the longest number.
                let digits = u16::try_from(last.to_string().len()).unwrap_or(1);
                let width = self.ctx.extent(Extent::Marker)
                    + self.ctx.extent(Extent::MarkerDigit) * f32::from(digits.saturating_sub(1));
                let items: Vec<Element<'static, Message>> = items
                    .into_iter()
                    .zip(0u64..)
                    .map(|(item, index)| {
                        let marker = start.map_or_else(
                            || "•".to_owned(),
                            |start| format!("{}.", start.saturating_add(index)),
                        );
                        row![
                            self.ctx.label(marker, self.size, p.muted).width(width),
                            self.blocks(item, color, Spacing::Xs),
                        ]
                        .spacing(self.ctx.space(Spacing::Xs))
                        .into()
                    })
                    .collect();
                column(items).spacing(self.ctx.space(Spacing::Xs)).into()
            }
            Block::Table(table) => table::view(self.ctx, table, Type::Body, color),
            Block::Rule => container(column![])
                .width(Length::Fill)
                .height(HAIRLINE)
                .style(theme::flat(p.border))
                .into(),
        }
    }
}

/// Space kept clear around an inline code chip, whose padding does not move its neighbours.
const CODE_GAP: &str = "\u{2009}";

/// Whether a code chip gets a gap before and after, given the characters next to it.
fn code_gaps(before: Option<char>, after: Option<char>) -> (bool, bool) {
    (
        before.is_some(),
        after.is_some_and(|c| !matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']')),
    )
}

/// One paragraph of styled runs; web links report clicks and nothing else.
fn rich(
    ctx: Ctx,
    runs: Vec<Run>,
    size: Type,
    color: Color,
    base: Font,
    (align, width): (Horizontal, Length),
) -> Element<'static, Message> {
    let p = ctx.pal;
    let size = ctx.text_size(size);
    let mut spans: Vec<Span<'static, String, Font>> = Vec::with_capacity(runs.len());
    let mut runs = runs.into_iter().peekable();
    let mut label = String::new();
    let mut before = None;
    while let Some(run) = runs.next() {
        let after = runs.peek().and_then(|next| next.text.chars().next());
        let (gap_before, gap_after) = if run.style.code {
            code_gaps(before, after)
        } else {
            (false, false)
        };
        before = run.text.chars().last();
        if gap_before {
            spans.push(span(CODE_GAP).font(base).size(size));
        }
        let mut font = if run.style.code { MONO } else { base };
        if run.style.bold {
            font.weight = SEMIBOLD.weight;
        }
        if run.style.italic {
            font.style = iced::font::Style::Italic;
        }
        let mut hint = None;
        if let Some(url) = &run.link {
            label.push_str(&run.text);
            if runs.peek().and_then(|next| next.link.as_ref()) != Some(url) {
                hint = link::hint(&label, url);
                label.clear();
            }
        }
        let mut part = span(run.text)
            .font(font)
            .size(size)
            .color(color)
            .strikethrough(run.style.strike);
        if run.style.code {
            part = part
                .size(ctx.text_size(Type::Code))
                .color(p.text)
                .background(p.raised)
                .border(
                    border::rounded(ctx.radius(Radius::Xs))
                        .color(p.border)
                        .width(HAIRLINE),
                )
                .padding([0.0, ctx.space(Spacing::Xs)]);
        }
        if let Some(url) = run.link.filter(|url| link::openable(url)) {
            part = part.color(p.accent).underline(true).link(url);
        }
        spans.push(part);
        if gap_after {
            spans.push(span(CODE_GAP).font(base).size(size));
        }
        if let Some(hint) = hint {
            spans.push(
                span(hint)
                    .font(base)
                    .size(ctx.text_size(Type::Small))
                    .color(p.muted),
            );
        }
    }
    rich_text(spans)
        .on_link_click(Message::OpenLink)
        .line_height(LineHeight::Relative(Type::Prose.style().line))
        .width(width)
        .align_x(align)
        .into()
}

/// Renders `source`, which may still be streaming.
pub(crate) fn markdown(
    ctx: Ctx,
    source: &str,
    key: &str,
    size: Type,
    color: Color,
) -> Element<'static, Message> {
    render(ctx, source, key, size, color, Length::Fill)
}

/// Like [`markdown`], but plain text takes only the width it needs, for a bubble.
pub(crate) fn markdown_hugging(
    ctx: Ctx,
    source: &str,
    key: &str,
    size: Type,
    color: Color,
) -> Element<'static, Message> {
    render(ctx, source, key, size, color, Length::Shrink)
}

fn render(
    ctx: Ctx,
    source: &str,
    key: &str,
    size: Type,
    color: Color,
    width: Length,
) -> Element<'static, Message> {
    let doc = parse::parse(source);
    let truncated = doc.truncated;
    let mut view = View {
        ctx,
        key,
        size,
        codes: 0,
        width,
    };
    let body = view.blocks(doc.blocks, color, Spacing::Md);
    if truncated {
        let note = ctx.label("Too long to show in full", Type::Caption, ctx.pal.muted);
        column![body, note].spacing(ctx.space(Spacing::Sm)).into()
    } else {
        body
    }
}

#[cfg(test)]
mod gap_tests {
    use crate::prelude::*;

    use super::code_gaps;

    #[test]
    fn code_chips_keep_off_their_neighbours() {
        assert_eq!(code_gaps(Some('g'), Some('a')), (true, true));
        assert_eq!(code_gaps(None, Some(' ')), (false, true));
        assert_eq!(code_gaps(Some(' '), Some('.')), (true, false));
        assert_eq!(code_gaps(Some(' '), None), (true, false));
    }
}
