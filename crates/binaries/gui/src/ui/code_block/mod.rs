//! One box of code or command output: language, copy, sideways scroll and optional folding.
use crate::prelude::*;

use std::sync::Arc;

use iced::widget::{Space, column, container, row, text};
use iced::{Center, Color, Element, Length};

use crate::app::Message;
use crate::theme::{self, Radius, Type};

use super::{Action, ActionKind, ActionState, Ctx, Line, MONO, Spacing, keyed_column};

mod sideways;

/// Lines laid out at most; copy keeps the rest.
pub(crate) const MAX_LINES: usize = 500;
/// Characters laid out per line at most.
pub(crate) const MAX_COLUMNS: usize = 2_000;
/// Lines of a folded block.
pub(crate) const FOLDED_LINES: usize = 10;
/// Lines per text widget, so an append reshapes only the last one.
const CODE_CHUNK_LINES: usize = 32;

struct Fold {
    open: bool,
    toggle: Message,
}

pub(crate) struct CodeBlock {
    ctx: Ctx,
    code: Arc<str>,
    id: String,
    language: Option<String>,
    fold: Option<Fold>,
    #[cfg(test)]
    whole: bool,
}

impl CodeBlock {
    #[cfg(test)]
    pub(crate) const CHUNK_LINES: usize = CODE_CHUNK_LINES;

    /// `id` must be unique among the code blocks on screen.
    pub(crate) fn new(ctx: Ctx, code: impl Into<Arc<str>>, id: impl Into<String>) -> Self {
        Self {
            ctx,
            code: code.into(),
            id: id.into(),
            language: None,
            fold: None,
            #[cfg(test)]
            whole: false,
        }
    }

    /// The body as one text, the reference for how chunks must look.
    #[cfg(test)]
    pub(crate) fn unchunked(mut self) -> Self {
        self.whole = true;
        self
    }

    pub(crate) fn language(mut self, language: Option<String>) -> Self {
        self.language = language;
        self
    }

    /// Shows the first [`FOLDED_LINES`] lines until `open`.
    pub(crate) fn fold(mut self, open: bool, toggle: Message) -> Self {
        self.fold = Some(Fold { open, toggle });
        self
    }
}

/// The first `max` lines with long ones cut, and how many lines are left out.
fn visible(code: &str, max: usize) -> (String, usize) {
    let mut lines = code.split('\n');
    let mut shown = String::new();
    for (index, line) in lines.by_ref().take(max).enumerate() {
        if index > 0 {
            shown.push('\n');
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        match line.char_indices().nth(MAX_COLUMNS) {
            Some((end, _)) => {
                shown.push_str(line.get(..end).unwrap_or_default());
                shown.push('…');
            }
            None => shown.push_str(line),
        }
    }
    (shown, lines.count())
}

fn right_to_left(c: char) -> bool {
    matches!(c, '\u{590}'..='\u{8ff}' | '\u{200f}' | '\u{202b}' | '\u{202e}' | '\u{2067}'
        | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}'
        | '\u{10800}'..='\u{10fff}' | '\u{1e800}'..='\u{1efff}')
}

/// Every line break the shaper knows ("\r", "\r\n", "\n\r") written as "\n".
fn unify_breaks(text: &str) -> String {
    let mut unified = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if matches!(c, '\r' | '\n') {
            chars.next_if(|&next| matches!(next, '\r' | '\n') && next != c);
            unified.push('\n');
        } else {
            unified.push(c);
        }
    }
    unified
}

/// `text` cut every [`CODE_CHUNK_LINES`] lines, without the newline between chunks.
fn chunks(text: &str) -> Vec<&str> {
    // Right-to-left lines align to their text's width, so such a block stays whole.
    if text.contains(right_to_left) {
        return vec![text];
    }
    let mut chunks = Vec::new();
    let mut rest = text;
    while let Some((end, _)) = rest.match_indices('\n').nth(CODE_CHUNK_LINES - 1) {
        let (head, tail) = rest.split_at(end);
        chunks.push(head);
        rest = tail.get(1..).unwrap_or_default();
    }
    chunks.push(rest);
    chunks
}

/// The code as stacked chunks that look like one text.
fn body<'a>(ctx: Ctx, shown: &str, color: Color) -> Element<'a, Message> {
    // Chosen for the whole block: basic shaping draws tabs differently.
    let shaping = if shown.is_ascii() {
        text::Shaping::Basic
    } else {
        text::Shaping::Advanced
    };
    let shown = unify_breaks(shown);
    keyed_column(
        chunks(&shown)
            .into_iter()
            .enumerate()
            .map(|(index, chunk)| (index, paragraph(ctx, chunk, color).shaping(shaping).into())),
    )
    .into()
}

fn paragraph<'a>(ctx: Ctx, code: &str, color: Color) -> text::Text<'a> {
    text(code.to_owned())
        .font(MONO)
        .size(ctx.text_size(Type::Code))
        .color(color)
        .line_height(Type::Code.style().line)
        .wrapping(text::Wrapping::None)
}

impl<'a> From<CodeBlock> for Element<'a, Message> {
    fn from(block: CodeBlock) -> Self {
        let ctx = block.ctx;
        let p = ctx.pal;
        let open = block.fold.as_ref().is_none_or(|fold| fold.open);
        let folds = block.fold.is_some() && block.code.split('\n').nth(FOLDED_LINES).is_some();
        let (shown, hidden) = visible(&block.code, if open { MAX_LINES } else { FOLDED_LINES });
        let mut header = row![
            Line::new(ctx, block.language.unwrap_or_default())
                .font(MONO)
                .size(Type::Caption)
                .color(p.muted),
            Space::new().width(Length::Fill),
        ]
        .spacing(ctx.space(Spacing::Xs))
        .align_y(Center);
        if let Some(fold) = block.fold.filter(|_| folds) {
            let label = if fold.open { "Collapse" } else { "Expand" };
            header = header.push(
                Action::new(label, ActionKind::Ghost, ActionState::Enabled(fold.toggle))
                    .id(format!("fold-code:{}", block.id))
                    .view(ctx),
            );
        }
        header = header.push(
            Action::new(
                "Copy",
                ActionKind::Ghost,
                ActionState::Enabled(Message::CopyText(block.code)),
            )
            .id(format!("copy-code:{}", block.id))
            .view(ctx),
        );
        #[cfg(not(test))]
        let body = body(ctx, &shown, p.text);
        #[cfg(test)]
        let body = if block.whole {
            paragraph(ctx, &shown, p.text).into()
        } else {
            body(ctx, &shown, p.text)
        };
        let mut content = column![
            container(header).padding(
                iced::padding::left(ctx.space(Spacing::Lg))
                    .right(ctx.space(Spacing::Xs))
                    .top(ctx.space(Spacing::Xs))
            ),
            sideways::scroll(
                ctx,
                container(body).padding(
                    iced::padding::horizontal(ctx.space(Spacing::Lg))
                        .top(ctx.space(Spacing::Xs))
                        .bottom(ctx.space(Spacing::Lg))
                )
            ),
        ];
        if hidden > 0 {
            let note = if open {
                format!("{hidden} more lines; Copy has them all")
            } else {
                format!("{hidden} more lines")
            };
            content = content.push(container(ctx.label(note, Type::Caption, p.muted)).padding(
                iced::padding::left(ctx.space(Spacing::Lg)).bottom(ctx.space(Spacing::Md)),
            ));
        }
        container(content)
            .width(Length::Fill)
            .clip(true)
            .style(theme::bordered(p, p.code_bg, ctx.radius(Radius::Md)))
            .into()
    }
}

#[cfg(test)]
mod tests;
