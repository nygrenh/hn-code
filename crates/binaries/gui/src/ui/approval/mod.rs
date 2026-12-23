//! The question the agent waits on: what it wants to do, and the answers.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{Space, column, row};
use iced::{Center, Color, Element, Length};

use crate::app::Message;
use crate::icons::{Icon, icon};
use crate::theme::{IconSize, Radius, Type};

use super::surface::boxed;
use super::{Action, Ctx, SEMIBOLD, SizeClass, Spacing, Tone, mono_para, para};

pub(crate) struct ApprovalCard<'a> {
    icon: Icon,
    question: String,
    reason: Option<String>,
    detail: Option<String>,
    place: Option<String>,
    preview: Option<Element<'a, Message>>,
    allow: Vec<Action>,
    deny: Option<Action>,
    note: Option<Element<'a, Message>>,
}

impl<'a> ApprovalCard<'a> {
    pub(crate) fn new(icon: Icon, question: impl Into<String>) -> Self {
        Self {
            icon,
            question: question.into(),
            reason: None,
            detail: None,
            place: None,
            preview: None,
            allow: Vec::new(),
            deny: None,
            note: None,
        }
    }

    pub(crate) fn reason(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }

    /// The exact command or path, in monospace.
    pub(crate) fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// The folder a command starts in, under the detail.
    pub(crate) fn place(mut self, place: impl Into<String>) -> Self {
        self.place = Some(place.into());
        self
    }

    /// What the call would change, under the detail.
    pub(crate) fn preview(mut self, preview: impl Into<Element<'a, Message>>) -> Self {
        self.preview = Some(preview.into());
        self
    }

    /// The ways to say yes, most common first.
    pub(crate) fn allow(mut self, actions: impl IntoIterator<Item = Action>) -> Self {
        self.allow = actions.into_iter().collect();
        self
    }

    /// Kept apart from the ways to say yes.
    pub(crate) fn deny(mut self, action: Action) -> Self {
        self.deny = Some(action);
        self
    }

    /// Extra content under the answers, such as an editor or a sending status.
    pub(crate) fn note(mut self, note: impl Into<Element<'a, Message>>) -> Self {
        self.note = Some(note.into());
        self
    }

    pub(crate) fn view(self, ctx: Ctx) -> Element<'a, Message> {
        let p = ctx.pal;
        let tone = Tone::Warning.color(p);
        let gap = ctx.space(Spacing::Sm);
        let mut body = column![
            row![
                icon(self.icon, ctx.icon_size(IconSize::Lg), tone),
                para(ctx, self.question, Type::Prose, p.text).font(SEMIBOLD),
            ]
            .spacing(ctx.space(Spacing::Md))
            .align_y(Center)
        ]
        .spacing(ctx.space(Spacing::Md))
        .width(Length::Fill);
        if let Some(reason) = self.reason {
            body = body.push(para(ctx, reason, Type::Body, p.muted));
        }
        if let Some(detail) = self.detail {
            body = body.push(
                boxed(
                    mono_para(ctx, detail, Type::Code, p.text),
                    p.code_bg,
                    Color::TRANSPARENT,
                    ctx.radius(Radius::Md),
                )
                .padding([gap, ctx.space(Spacing::Md)])
                .width(Length::Fill),
            );
        }
        if let Some(place) = self.place {
            body = body.push(para(ctx, place, Type::Body, p.text));
        }
        if let Some(preview) = self.preview {
            body = body.push(preview);
        }
        let answered = self.allow.is_empty() && self.deny.is_none();
        let allow = self.allow.into_iter().map(|a| a.view(ctx));
        let deny = self.deny.map(|a| a.view(ctx));
        // Narrow cards wrap; wide ones push refusal to the far side.
        let answers: Element<'a, Message> = if ctx.size == SizeClass::Compact {
            row(allow.chain(deny)).spacing(gap).wrap().into()
        } else {
            let mut answers = row(allow).spacing(gap).align_y(Center);
            if let Some(deny) = deny {
                answers = answers.push(Space::new().width(Length::Fill)).push(deny);
            }
            answers.into()
        };
        if !answered {
            body = body.push(answers);
        }
        if let Some(note) = self.note {
            body = body.push(note);
        }
        boxed(body, p.surface, tone, ctx.radius(Radius::Xl))
            .padding(ctx.space(Spacing::Lg))
            .width(Length::Fill)
            .into()
    }
}
