//! What went wrong and what to do about it, with the raw detail on request.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{column, row};
use iced::{Center, Color, Element, Length};

use crate::app::{Message, Severity};
use crate::icons::{Icon, icon};
use crate::theme::{IconSize, Radius, Type};

use super::surface::boxed;
use super::{
    Action, ActionBar, ActionKind, ActionState, Ctx, Line, SEMIBOLD, Spacing, Tone, mono_para, para,
};

pub(crate) struct Problem {
    severity: Severity,
    title: String,
    body: Option<String>,
    details: Option<(String, bool, Message)>,
    actions: Vec<Action>,
    dense: bool,
}

/// The shape and colour of each severity.
fn mark(severity: Severity) -> (Icon, Tone) {
    match severity {
        Severity::Info => (Icon::Info, Tone::Info),
        Severity::Warning => (Icon::Alert, Tone::Warning),
        Severity::Error => (Icon::CircleX, Tone::Danger),
    }
}

impl Problem {
    pub(crate) fn new(severity: Severity, title: impl Into<String>) -> Self {
        Self {
            severity,
            title: title.into(),
            body: None,
            details: None,
            actions: Vec::new(),
            dense: false,
        }
    }

    pub(crate) fn body(mut self, body: impl Into<String>) -> Self {
        self.body = Some(body.into());
        self
    }

    /// Technical text shown while `open`.
    pub(crate) fn details(mut self, text: impl Into<String>, open: bool, toggle: Message) -> Self {
        self.details = Some((text.into(), open, toggle));
        self
    }

    pub(crate) fn actions(mut self, actions: impl IntoIterator<Item = Action>) -> Self {
        self.actions = actions.into_iter().collect();
        self
    }

    /// Tighter padding, for toasts.
    pub(crate) const fn dense(mut self) -> Self {
        self.dense = true;
        self
    }

    pub(crate) fn view<'a>(self, ctx: Ctx) -> Element<'a, Message> {
        let p = ctx.pal;
        let (shape, tone) = mark(self.severity);
        let mut col = column![
            row![
                icon(shape, ctx.icon_size(IconSize::Md), tone.color(p)),
                para(ctx, self.title, Type::Body, p.text).font(SEMIBOLD),
            ]
            .spacing(ctx.space(Spacing::Sm))
            .align_y(Center)
        ]
        .spacing(ctx.space(Spacing::Xs))
        .width(Length::Fill);
        if let Some(body) = self.body {
            col = col.push(para(ctx, body, Type::Small, p.muted));
        }
        let mut actions = self.actions;
        if let Some((text, open, toggle)) = self.details {
            if open {
                col = col.push(
                    boxed(
                        mono_para(ctx, text, Type::Code, p.muted),
                        p.code_bg,
                        Color::TRANSPARENT,
                        ctx.radius(Radius::Sm),
                    )
                    .padding(ctx.space(Spacing::Sm))
                    .width(Length::Fill),
                );
            }
            let label = if open { "Hide details" } else { "Details" };
            actions.push(Action::new(
                label,
                ActionKind::Ghost,
                ActionState::Enabled(toggle),
            ));
        }
        if !actions.is_empty() {
            col = col.push(ActionBar::new(ctx, Line::new(ctx, ""), actions));
        }
        let padding = if self.dense { Spacing::Sm } else { Spacing::Md };
        boxed(col, p.raised, p.border_strong, ctx.radius(Radius::Md))
            .padding(ctx.space(padding))
            .width(Length::Fill)
            .into()
    }
}
