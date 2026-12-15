//! One box of code or command output: language, copy, sideways scroll and optional folding.
use crate::prelude::*;

use iced::widget::{Space, column, container, row, text};
use iced::{Center, Element, Length};

use crate::app::Message;
use crate::theme::{self, Radius, Type};

use super::{Action, ActionKind, ActionState, Ctx, Line, MONO, Spacing};

mod sideways;

/// Lines laid out at most; copy keeps the rest.
pub(crate) const MAX_LINES: usize = 500;
/// Characters laid out per line at most.
pub(crate) const MAX_COLUMNS: usize = 2_000;
/// Lines of a folded block.
pub(crate) const FOLDED_LINES: usize = 10;

struct Fold {
    open: bool,
    toggle: Message,
}

pub(crate) struct CodeBlock {
    ctx: Ctx,
    code: String,
    id: String,
    language: Option<String>,
    fold: Option<Fold>,
}

impl CodeBlock {
    /// `id` must be unique among the code blocks on screen.
    pub(crate) fn new(ctx: Ctx, code: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            ctx,
            code: code.into(),
            id: id.into(),
            language: None,
            fold: None,
        }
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
        let body = text(shown)
            .font(MONO)
            .size(ctx.text_size(Type::Code))
            .color(p.text)
            .line_height(Type::Code.style().line)
            .wrapping(text::Wrapping::None);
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
