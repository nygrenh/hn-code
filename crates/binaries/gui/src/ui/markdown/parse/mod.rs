//! Markdown to a bounded block tree. Pure; input is untrusted and may be cut mid-stream.
use crate::prelude::*;

use std::sync::Arc;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

/// Source bytes parsed; the rest is dropped and reported.
pub(crate) const MAX_SOURCE: usize = 128 * 1024;
/// Parser events read; bounds the widget count.
pub(crate) const MAX_EVENTS: usize = 20_000;
/// Nested quotes and lists; deeper content joins the last level, keeping recursion shallow.
pub(crate) const MAX_DEPTH: usize = 8;
/// Styled runs; later text keeps the previous style.
pub(crate) const MAX_RUNS: usize = 4_000;
/// Table columns shown.
pub(crate) const MAX_COLUMNS: usize = 12;
/// Table body rows shown.
pub(crate) const MAX_ROWS: usize = 200;
const MAX_LANGUAGE: usize = 24;

/// A parsed document.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Doc {
    pub(crate) blocks: Vec<Block>,
    /// Some of the source is not shown.
    pub(crate) truncated: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Block {
    Paragraph(Vec<Run>),
    Heading(u8, Vec<Run>),
    Code {
        language: Option<String>,
        code: Arc<str>,
    },
    Quote(Vec<Block>),
    List {
        /// First number of an ordered list.
        start: Option<u64>,
        items: Vec<Vec<Block>>,
    },
    Table(Table),
    Rule,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Table {
    pub(crate) align: Vec<Align>,
    pub(crate) header: Vec<Vec<Run>>,
    pub(crate) rows: Vec<Vec<Vec<Run>>>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Align {
    #[default]
    Start,
    Center,
    End,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Style {
    pub(crate) bold: bool,
    pub(crate) italic: bool,
    pub(crate) strike: bool,
    pub(crate) code: bool,
}

/// Text in one style.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Run {
    pub(crate) text: String,
    pub(crate) style: Style,
    /// Destination as written; not validated.
    pub(crate) link: Option<String>,
}

/// An open container.
enum Frame {
    Quote(Vec<Block>),
    List(Option<u64>, Vec<Vec<Block>>),
    Item(Vec<Block>),
}

#[derive(Default)]
struct Builder {
    root: Vec<Block>,
    stack: Vec<Frame>,
    /// Per open quote, list or item: whether it pushed a frame.
    framed: Vec<bool>,
    runs: Vec<Run>,
    run_count: usize,
    bold: usize,
    italic: usize,
    strike: usize,
    links: Vec<String>,
    code: Option<(Option<String>, String)>,
    table: Option<Table>,
    row: Vec<Vec<Run>>,
    truncated: bool,
}

impl Builder {
    fn blocks(&mut self) -> &mut Vec<Block> {
        for frame in self.stack.iter_mut().rev() {
            match frame {
                Frame::Quote(blocks) | Frame::Item(blocks) => return blocks,
                Frame::List(..) => {}
            }
        }
        &mut self.root
    }

    fn push(&mut self, block: Block) {
        self.blocks().push(block);
    }

    /// Closes loose inline text, as in tight list items.
    fn flush(&mut self) {
        if !self.runs.is_empty() {
            let runs = std::mem::take(&mut self.runs);
            self.push(Block::Paragraph(runs));
        }
    }

    fn text(&mut self, text: &str, code: bool) {
        if let Some((_, body)) = &mut self.code {
            body.push_str(text);
            return;
        }
        if text.is_empty() {
            return;
        }
        let style = Style {
            bold: self.bold > 0,
            italic: self.italic > 0,
            strike: self.strike > 0,
            code,
        };
        let link = self.links.last();
        let full = self.run_count >= MAX_RUNS;
        if let Some(last) = self.runs.last_mut()
            && (full || (last.style == style && last.link.as_ref() == link))
        {
            last.text.push_str(text);
            return;
        }
        self.run_count += 1;
        self.runs.push(Run {
            text: text.to_owned(),
            style,
            link: link.cloned(),
        });
    }

    fn open(&mut self, frame: Frame) {
        let fits = self.stack.len() < MAX_DEPTH
            && (!matches!(frame, Frame::Item(_))
                || matches!(self.stack.last(), Some(Frame::List(..))));
        self.framed.push(fits);
        if fits {
            self.stack.push(frame);
        }
    }

    fn close(&mut self) {
        if self.framed.pop() != Some(true) {
            return;
        }
        match self.stack.pop() {
            Some(Frame::Quote(blocks)) => self.push(Block::Quote(blocks)),
            Some(Frame::List(start, items)) => self.push(Block::List { start, items }),
            Some(Frame::Item(blocks)) => {
                if let Some(Frame::List(_, items)) = self.stack.last_mut() {
                    items.push(blocks);
                }
            }
            None => {}
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph | Tag::Heading { .. } | Tag::HtmlBlock => self.flush(),
            Tag::BlockQuote(_) => {
                self.flush();
                self.open(Frame::Quote(Vec::new()));
            }
            Tag::List(start) => {
                self.flush();
                self.open(Frame::List(start, Vec::new()));
            }
            Tag::Item => {
                self.flush();
                self.open(Frame::Item(Vec::new()));
            }
            Tag::CodeBlock(kind) => {
                self.flush();
                let language = match kind {
                    CodeBlockKind::Fenced(info) => language(&info),
                    CodeBlockKind::Indented => None,
                };
                self.code = Some((language, String::new()));
            }
            Tag::Table(align) => {
                self.flush();
                self.truncated |= align.len() > MAX_COLUMNS;
                let align = align
                    .into_iter()
                    .take(MAX_COLUMNS)
                    .map(|align| match align {
                        Alignment::Center => Align::Center,
                        Alignment::Right => Align::End,
                        Alignment::None | Alignment::Left => Align::Start,
                    })
                    .collect();
                self.table = Some(Table {
                    align,
                    ..Table::default()
                });
            }
            Tag::Emphasis => self.italic += 1,
            Tag::Strong => self.bold += 1,
            Tag::Strikethrough => self.strike += 1,
            // Images are never fetched: they read as links to their source.
            Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                self.links.push(dest_url.into_string());
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::HtmlBlock => self.flush(),
            TagEnd::Heading(level) => {
                let runs = std::mem::take(&mut self.runs);
                self.push(Block::Heading(level as u8, runs));
            }
            TagEnd::BlockQuote(_) | TagEnd::List(_) | TagEnd::Item => {
                self.flush();
                self.close();
            }
            TagEnd::CodeBlock => self.end_code(),
            TagEnd::TableCell => {
                let cell = std::mem::take(&mut self.runs);
                if self.row.len() < MAX_COLUMNS {
                    self.row.push(cell);
                }
            }
            TagEnd::TableHead => {
                let row = std::mem::take(&mut self.row);
                if let Some(table) = &mut self.table {
                    table.header = row;
                }
            }
            TagEnd::TableRow => {
                let row = std::mem::take(&mut self.row);
                if let Some(table) = &mut self.table {
                    if table.rows.len() < MAX_ROWS {
                        table.rows.push(row);
                    } else {
                        self.truncated = true;
                    }
                }
            }
            TagEnd::Table => self.end_table(),
            TagEnd::Emphasis => self.italic = self.italic.saturating_sub(1),
            TagEnd::Strong => self.bold = self.bold.saturating_sub(1),
            TagEnd::Strikethrough => self.strike = self.strike.saturating_sub(1),
            TagEnd::Link | TagEnd::Image => drop(self.links.pop()),
            _ => {}
        }
    }

    fn end_code(&mut self) {
        if let Some((language, mut code)) = self.code.take() {
            if code.ends_with('\n') {
                code.pop();
            }
            let code = code.into();
            self.push(Block::Code { language, code });
        }
    }

    fn end_table(&mut self) {
        if let Some(table) = self.table.take() {
            self.push(Block::Table(table));
        }
    }

    fn finish(mut self) -> Doc {
        // Containers are still open only when the event budget ran out.
        self.end_code();
        self.end_table();
        self.flush();
        while !self.framed.is_empty() {
            self.close();
        }
        Doc {
            blocks: self.root,
            truncated: self.truncated,
        }
    }
}

fn language(info: &str) -> Option<String> {
    let word = info.split([' ', '\t', ',', '{']).find(|w| !w.is_empty())?;
    Some(word.chars().take(MAX_LANGUAGE).collect())
}

/// The longest prefix of `source` within [`MAX_SOURCE`].
fn bounded(source: &str) -> (&str, bool) {
    if source.len() <= MAX_SOURCE {
        return (source, false);
    }
    let end = source.floor_char_boundary(MAX_SOURCE);
    (source.get(..end).unwrap_or_default(), true)
}

/// Parses `source`; line breaks are kept as written.
pub(crate) fn parse(source: &str) -> Doc {
    crate::perf::count(|c| c.markdown_parses += 1);
    let (source, truncated) = bounded(source);
    let mut builder = Builder {
        truncated,
        ..Builder::default()
    };
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
    for (count, event) in Parser::new_ext(source, options).enumerate() {
        if count >= MAX_EVENTS {
            builder.truncated = true;
            break;
        }
        match event {
            Event::Start(tag) => builder.start(tag),
            Event::End(tag) => builder.end(tag),
            // HTML is shown as written, never interpreted.
            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => {
                builder.text(&text, false);
            }
            Event::Code(text) => builder.text(&text, true),
            Event::SoftBreak | Event::HardBreak => builder.text("\n", false),
            Event::Rule => {
                builder.flush();
                builder.push(Block::Rule);
            }
            _ => {}
        }
    }
    builder.finish()
}

#[cfg(test)]
mod tests;
