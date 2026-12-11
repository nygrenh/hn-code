//! A clipped long value with expand and copy controls.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{column, container};
use iced::{Element, Length};

use crate::app::Message;

use super::super::{
    Action, ActionBar, ActionKind, ActionState, Ctx, Line, Spacing, mono_para, para,
};

const PREVIEW_HEIGHT: f32 = 120.0;

pub(crate) struct Block {
    ctx: Ctx,
    text: String,
    expanded: bool,
    toggle: Message,
    copy: Message,
    monospace: bool,
}

impl Block {
    pub(crate) fn new(
        ctx: Ctx,
        text: impl Into<String>,
        expanded: bool,
        toggle: Message,
        copy: Message,
    ) -> Self {
        Self {
            ctx,
            text: text.into(),
            expanded,
            toggle,
            copy,
            monospace: false,
        }
    }

    pub(crate) const fn monospace(mut self) -> Self {
        self.monospace = true;
        self
    }
}

impl<'a> From<Block> for Element<'a, Message> {
    fn from(block: Block) -> Self {
        let ctx = block.ctx;
        let pal = ctx.pal;
        let text = if block.monospace {
            mono_para(ctx, block.text, 12.0, pal.text)
        } else {
            para(ctx, block.text, 13.0, pal.text)
        };
        let mut body = container(text)
            .padding(Spacing::Md.pixels())
            .width(Length::Fill)
            .clip(true)
            .style(crate::theme::card(pal, crate::theme::R_SM));
        if !block.expanded {
            body = body.max_height(PREVIEW_HEIGHT);
        }
        let toggle = if block.expanded { "Collapse" } else { "Expand" };
        column![
            body,
            ActionBar::new(
                ctx,
                Line::new(ctx, ""),
                [
                    Action::new(
                        toggle,
                        ActionKind::Ghost,
                        ActionState::Enabled(block.toggle)
                    ),
                    Action::new("Copy", ActionKind::Ghost, ActionState::Enabled(block.copy)),
                ]
            ),
        ]
        .spacing(Spacing::Xs.pixels())
        .width(Length::Fill)
        .into()
    }
}
