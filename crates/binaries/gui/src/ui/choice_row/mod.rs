//! A full-width option with a title, an explanation and a mark.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::Wording;
use iced::widget::{Space, column, container, row};
use iced::{Center, Color, Element, Length};

use crate::app::Message;
use crate::icons::{Icon, icon};
use crate::theme::{self, HAIRLINE, IconSize, Radius, Type};

use super::pressable::{Face, Pressable};
use super::surface::boxed;
use super::{ActionState, Ctx, Line, Spacing, para};

/// How a row shows whether it is picked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mark {
    /// One of several: a check on the right of the picked row.
    Tick(bool),
    /// Independent: a box on the left.
    Box(bool),
    /// Always on and not changeable.
    Locked,
}

pub(crate) struct ChoiceRow {
    title: String,
    state: ActionState,
    mark: Mark,
    detail: Option<String>,
    icon: Option<Icon>,
    meta: Option<String>,
    id: Option<iced::advanced::widget::Id>,
}

impl ChoiceRow {
    pub(crate) fn new(title: impl Into<String>, mark: Mark, state: ActionState) -> Self {
        Self {
            title: title.into(),
            state,
            mark,
            detail: None,
            icon: None,
            meta: None,
            id: None,
        }
    }

    pub(crate) fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub(crate) const fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Names the row for keyboard focus.
    pub(crate) fn id(mut self, id: impl Into<iced::advanced::widget::Id>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// A short fact at the right edge.
    pub(crate) fn meta(mut self, meta: impl Into<String>) -> Self {
        self.meta = Some(meta.into());
        self
    }

    pub(crate) fn view<'a>(self, ctx: Ctx) -> Element<'a, Message> {
        let p = ctx.pal;
        let enabled = matches!(self.state, ActionState::Enabled(_));
        let title = if enabled || self.mark == Mark::Locked {
            p.text
        } else {
            p.muted
        };
        let tick = ctx.icon_size(IconSize::Md);
        let mut content = row![].spacing(ctx.space(Spacing::Md)).align_y(Center);
        match self.mark {
            Mark::Box(on) => content = content.push(checkbox(ctx, on)),
            Mark::Locked => {
                content = content.push(
                    container(icon(Icon::Check, tick, p.muted))
                        .center_x(ctx.icon_size(IconSize::Lg)),
                );
            }
            Mark::Tick(_) => {}
        }
        if let Some(i) = self.icon {
            content = content.push(icon(i, ctx.icon_size(IconSize::Md), p.muted));
        }
        let mut text = column![Line::new(ctx, self.title.clone()).color(title)]
            .spacing(ctx.space(Spacing::Xxs))
            .width(Length::Fill);
        if let Some(detail) = self.detail {
            text = text.push(para(ctx, detail, Type::Small, p.muted));
        }
        // A narrow row puts the meta under the title, which would otherwise lose its width.
        let meta = self.meta.map(|meta| para(ctx, meta, Type::Small, p.muted));
        let aside = if ctx.compact {
            if let Some(meta) = meta {
                text = text.push(meta);
            }
            None
        } else {
            meta
        };
        content = content.push(text);
        if let Some(meta) = aside {
            content = content.push(meta);
        }
        let picked = self.mark == Mark::Tick(true);
        match self.mark {
            Mark::Tick(true) => content = content.push(icon(Icon::Check, tick, p.accent)),
            Mark::Tick(false) => content = content.push(Space::new().width(tick)),
            Mark::Box(_) | Mark::Locked => {}
        }
        let state = if self.mark == Mark::Locked {
            ActionState::Disabled(Wording::label("Always on"))
        } else {
            self.state
        };
        Pressable {
            label: self.title,
            state,
            face: Face {
                background: picked.then_some(p.active),
                hover: if picked { p.active } else { p.hover },
                border: if picked { p.accent } else { Color::TRANSPARENT },
                radius: ctx.radius(Radius::Md),
                under: p.raised,
            },
            width: Length::Fill,
            padding: [ctx.space(Spacing::Sm), ctx.space(Spacing::Md)].into(),
        }
        .view_as(ctx, content, self.id)
    }
}

fn checkbox<'a>(ctx: Ctx, on: bool) -> Element<'a, Message> {
    let p = ctx.pal;
    let edge = ctx.icon_size(IconSize::Lg);
    let mark: Element<'a, Message> = if on {
        icon(Icon::Check, ctx.icon_size(IconSize::Xs), p.on_accent).into()
    } else {
        Space::new().into()
    };
    let (background, border) = if on {
        (p.accent, p.accent)
    } else {
        (Color::TRANSPARENT, p.border_strong)
    };
    boxed(mark, background, border, ctx.radius(Radius::Xs))
        .center_x(edge)
        .center_y(edge)
        .into()
}
