//! Block Markdown for transcript text.
use crate::prelude::*;

use iced::alignment::Horizontal;
use iced::widget::text::{LineHeight, Span};
use iced::widget::{column, container, rich_text, row, span};
use iced::{Color, Element, Font, Length, border};

use crate::app::Message;
use crate::theme;

use super::{CodeBlock, Ctx, MONO, SEMIBOLD, Spacing};
use parse::{Block, Run};

pub(crate) use link::openable;

mod link;
mod parse;
mod table;

const LINE_HEIGHT: f32 = 1.55;
const MARKER_WIDTH: f32 = 18.0;
const MARKER_DIGIT: f32 = 8.0;
const QUOTE_BAR: f32 = 3.0;

struct View<'k> {
    ctx: Ctx,
    /// Distinguishes this text's code copy actions from others.
    key: &'k str,
    size: f32,
    codes: usize,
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
            .spacing(gap.pixels())
            .width(Length::Fill)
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
                Horizontal::Left,
            ),
            Block::Heading(level, runs) => {
                let extra = match level {
                    1 => 6.0,
                    2 => 3.0,
                    3 => 1.0,
                    _ => 0.0,
                };
                rich(
                    self.ctx,
                    runs,
                    self.size + extra,
                    color,
                    SEMIBOLD,
                    Horizontal::Left,
                )
            }
            Block::Code { language, code } => {
                self.codes += 1;
                CodeBlock::new(self.ctx, code, format!("{}:{}", self.key, self.codes))
                    .language(language)
                    .into()
            }
            Block::Quote(blocks) => row![
                container(column![])
                    .width(QUOTE_BAR)
                    .height(Length::Fill)
                    .style(theme::pill(p.border_strong, QUOTE_BAR)),
                self.blocks(blocks, p.muted, Spacing::Md),
            ]
            .spacing(Spacing::Md.pixels())
            .height(Length::Shrink)
            .into(),
            Block::List { start, items } => {
                let last = start.map_or(0, |s| s.saturating_add(items.len() as u64));
                // Room for the longest number.
                let digits = u16::try_from(last.to_string().len()).unwrap_or(1);
                let width = MARKER_WIDTH + MARKER_DIGIT * f32::from(digits.saturating_sub(1));
                let items: Vec<Element<'static, Message>> = items
                    .into_iter()
                    .zip(0u64..)
                    .map(|(item, index)| {
                        let marker = start.map_or_else(
                            || "•".to_owned(),
                            |start| format!("{}.", start.saturating_add(index)),
                        );
                        row![
                            self.ctx
                                .label(marker, self.size, p.muted)
                                .line_height(LINE_HEIGHT)
                                .width(self.ctx.ui(width)),
                            self.blocks(item, color, Spacing::Xs),
                        ]
                        .spacing(Spacing::Xs.pixels())
                        .into()
                    })
                    .collect();
                column(items).spacing(Spacing::Xs.pixels()).into()
            }
            Block::Table(table) => table::view(self.ctx, table, self.size - 1.0, color),
            Block::Rule => container(column![])
                .width(Length::Fill)
                .height(1)
                .style(theme::flat(p.border))
                .into(),
        }
    }
}

/// One paragraph of styled runs; web links report clicks and nothing else.
fn rich(
    ctx: Ctx,
    runs: Vec<Run>,
    size: f32,
    color: Color,
    base: Font,
    align: Horizontal,
) -> Element<'static, Message> {
    let p = ctx.pal;
    let size = ctx.ui(size);
    let mut spans: Vec<Span<'static, String, Font>> = Vec::with_capacity(runs.len());
    let mut runs = runs.into_iter().peekable();
    let mut label = String::new();
    while let Some(run) = runs.next() {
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
                .size(size - 1.5)
                .color(p.text)
                .background(p.raised)
                .border(border::rounded(4).color(p.border).width(1))
                .padding([0.0, Spacing::Xs.pixels()]);
        }
        if let Some(url) = run.link.filter(|url| link::openable(url)) {
            part = part.color(p.accent).underline(true).link(url);
        }
        spans.push(part);
        if let Some(hint) = hint {
            spans.push(span(hint).font(base).size(size - 1.5).color(p.muted));
        }
    }
    rich_text(spans)
        .on_link_click(Message::OpenLink)
        .line_height(LineHeight::Relative(LINE_HEIGHT))
        .width(Length::Fill)
        .align_x(align)
        .into()
}

/// Renders `source`, which may still be streaming.
pub(crate) fn markdown(
    ctx: Ctx,
    source: &str,
    key: &str,
    size: f32,
    color: Color,
) -> Element<'static, Message> {
    let doc = parse::parse(source);
    let truncated = doc.truncated;
    let mut view = View {
        ctx,
        key,
        size,
        codes: 0,
    };
    let body = view.blocks(doc.blocks, color, Spacing::Md);
    if truncated {
        let note = ctx.label("Too long to show in full", 11.5, ctx.pal.muted);
        column![body, note].spacing(Spacing::Sm.pixels()).into()
    } else {
        body
    }
}
