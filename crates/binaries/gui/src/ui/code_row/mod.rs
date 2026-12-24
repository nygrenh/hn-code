//! One row of a text file: its line number and its text.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::Element;
use iced::widget::{row, text};

use crate::app::Message;
use crate::theme::Type;

use super::Ctx;

/// The width of every character of the code font, relative to its size.
const ADVANCE: f32 = 0.6;

pub(crate) fn height(ctx: Ctx) -> f32 {
    ctx.text_size(Type::Code) * Type::Code.style().line
}

/// Characters that fit in `width`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the width of a window, and the cast saturates"
)]
pub(crate) fn columns(ctx: Ctx, width: f32) -> usize {
    (width / (ctx.text_size(Type::Code) * ADVANCE)) as usize
}

pub(crate) fn code_row<'a>(ctx: Ctx, number: String, line: String) -> Element<'a, Message> {
    let part = |shown, color| {
        ctx.mono(shown, Type::Code, color)
            .wrapping(text::Wrapping::None)
    };
    row![part(number, ctx.pal.muted), part(line, ctx.pal.text)].into()
}
