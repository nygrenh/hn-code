//! One line of what the agent did, with its details behind a chevron.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{Space, column, container, row};
use iced::{Center, Color, Element, Font, Length};

use crate::app::Message;
use crate::icons::{Icon, icon};
use crate::theme::{Control, IconSize, Radius, Type};

use super::pressable::{Face, Pressable};
use super::{ActionState, Ctx, Line, MONO, SizeClass, Spacing, Tone, para};

/// The fact at the right end of a row.
#[derive(Clone, Debug)]
pub(crate) enum ToolResult {
    Text {
        label: String,
        tone: Tone,
        icon: Option<Icon>,
    },
    /// Added and removed line counts.
    Changes { added: usize, removed: usize },
    /// Still going, with the time so far when known.
    Running { elapsed: Option<String> },
}

pub(crate) struct ToolRow<'a> {
    icon: Icon,
    verb: String,
    subject: String,
    result: Option<ToolResult>,
    disclosure: Option<(bool, Message)>,
    sentence: bool,
    body: Option<Element<'a, Message>>,
}

impl<'a> ToolRow<'a> {
    pub(crate) fn new(icon: Icon, verb: impl Into<String>, subject: impl Into<String>) -> Self {
        Self {
            icon,
            verb: verb.into(),
            subject: subject.into(),
            result: None,
            disclosure: None,
            sentence: false,
            body: None,
        }
    }

    pub(crate) fn result(mut self, result: ToolResult) -> Self {
        self.result = Some(result);
        self
    }

    /// Makes the header toggle `body`.
    pub(crate) fn disclosure(mut self, open: bool, toggle: Message) -> Self {
        self.disclosure = Some((open, toggle));
        self
    }

    /// The verb is a whole sentence and the subject a title: a narrow row puts it below.
    pub(crate) const fn sentence(mut self) -> Self {
        self.sentence = true;
        self
    }

    pub(crate) fn body(mut self, body: impl Into<Element<'a, Message>>) -> Self {
        self.body = Some(body.into());
        self
    }

    pub(crate) fn view(self, ctx: Ctx) -> Element<'a, Message> {
        let p = ctx.pal;
        let small = ctx.icon_size(IconSize::Sm);
        let open = self.disclosure.as_ref().is_some_and(|(open, _)| *open);
        let chevron: Element<'a, Message> = match &self.disclosure {
            Some((true, _)) => icon(Icon::ChevronDown, small, p.muted).into(),
            Some((false, _)) => icon(Icon::ChevronRight, small, p.muted).into(),
            None => Space::new().width(small).into(),
        };
        let subject = Line::new(ctx, self.subject)
            .font(if self.sentence { Font::DEFAULT } else { MONO })
            .size(Type::Small)
            .color(p.muted)
            .width(Length::Fill);
        let words: Element<'a, Message> = if self.sentence && ctx.size == SizeClass::Compact {
            let verb = para(ctx, self.verb.clone(), Type::Body, p.text);
            column![verb, subject].into()
        } else {
            row![Line::new(ctx, self.verb.clone()), subject]
                .spacing(ctx.space(Spacing::Md))
                .align_y(Center)
                .into()
        };
        let mut head = row![chevron, icon(self.icon, small, p.muted), words]
            .spacing(ctx.space(Spacing::Md))
            .align_y(Center);
        if let Some(result) = self.result {
            head = head.push(result_view(ctx, result));
        }
        let state = self.disclosure.map_or(ActionState::Pending, |(_, toggle)| {
            ActionState::Enabled(toggle)
        });
        let pressable = !matches!(state, ActionState::Pending);
        let padding = [ctx.space(Spacing::Xs), ctx.space(Spacing::Xs)];
        let head: Element<'a, Message> = if pressable {
            Pressable {
                label: self.verb,
                state,
                face: Face {
                    background: None,
                    hover: p.hover,
                    border: Color::TRANSPARENT,
                    radius: ctx.radius(Radius::Sm),
                    under: p.bg,
                },
                width: Length::Fill,
                padding: padding.into(),
            }
            .view(ctx, head)
        } else {
            container(head).padding(padding).width(Length::Fill).into()
        };
        let mut col = column![head]
            .spacing(ctx.space(Spacing::Xs))
            .width(Length::Fill);
        if let Some(body) = self.body.filter(|_| open) {
            col = col.push(body);
        }
        col.into()
    }
}

fn result_view<'a>(ctx: Ctx, result: ToolResult) -> Element<'a, Message> {
    let p = ctx.pal;
    let gap = ctx.space(Spacing::Xs);
    let small = ctx.icon_size(IconSize::Sm);
    match result {
        ToolResult::Text {
            label,
            tone,
            icon: mark,
        } => {
            let color = tone.color(p);
            let mut line = row![].spacing(gap).align_y(Center);
            if let Some(i) = mark {
                line = line.push(icon(i, small, color));
            }
            line.push(ctx.label(label, Type::Small, color)).into()
        }
        ToolResult::Changes { added, removed } => row![
            ctx.label(format!("+{added}"), Type::Small, p.green),
            ctx.label(format!("−{removed}"), Type::Small, p.red),
        ]
        .spacing(gap)
        .into(),
        ToolResult::Running { elapsed } => row![ctx.status_dot(p.accent, Control::DotLg, true)]
            .push(elapsed.map(|elapsed| ctx.label(elapsed, Type::Small, p.muted)))
            .spacing(ctx.space(Spacing::Sm))
            .align_y(Center)
            .into(),
    }
}
