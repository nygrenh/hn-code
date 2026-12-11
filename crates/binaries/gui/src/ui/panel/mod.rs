//! Panel chrome and list rows.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{Space, column, container, row};
use iced::{Color, Element, Length};

use crate::app::Message;
use crate::icons::Icon;
use crate::theme;
use crate::wizard::anchored;

use super::{
    Action, ActionBar, ActionKind, ActionState, Ctx, Line, MEDIUM, PANEL_RADIUS, Scroll, SizeClass,
    Spacing, Tip, modal_shadow, para, shadowed,
};

pub(crate) const PANEL_ID: &str = "ui-modal-panel";
pub(crate) const HEADER_ID: &str = "ui-modal-header";
pub(crate) const BODY_ID: &str = "ui-modal-body";
pub(crate) const FOOTER_ID: &str = "ui-modal-footer";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ModalSize {
    Small,
    Medium,
    Large,
}

impl ModalSize {
    const fn dimensions(self) -> (f32, f32) {
        match self {
            Self::Small => (400.0, 360.0),
            Self::Medium => (570.0, 540.0),
            Self::Large => (780.0, 740.0),
        }
    }
}

pub(crate) struct Modal<'a> {
    ctx: Ctx,
    title: String,
    size: ModalSize,
    body: Element<'a, Message>,
    footer: Vec<Action>,
    dismiss: Option<Message>,
}

impl<'a> Modal<'a> {
    pub(crate) fn new(
        ctx: Ctx,
        title: impl Into<String>,
        size: ModalSize,
        body: impl Into<Element<'a, Message>>,
        footer: impl IntoIterator<Item = Action>,
        dismiss: Option<Message>,
    ) -> Self {
        Self {
            ctx,
            title: title.into(),
            size,
            body: body.into(),
            footer: footer.into_iter().collect(),
            dismiss,
        }
    }
}

impl<'a> From<Modal<'a>> for Element<'a, Message> {
    fn from(modal: Modal<'a>) -> Self {
        let ctx = modal.ctx;
        let pal = ctx.pal;
        let (width, height) = modal.size.dimensions();
        let chrome = match ctx.size {
            SizeClass::Compact => Spacing::Md.pixels(),
            SizeClass::Medium | SizeClass::Wide => Spacing::Lg.pixels(),
        };
        let header = ActionBar::new(
            ctx,
            Line::new(ctx, modal.title).font(MEDIUM).size(17.0),
            modal.dismiss.map(|message| {
                Action::icon_only(
                    Icon::X,
                    Tip::new("Close"),
                    ActionKind::Ghost,
                    ActionState::Enabled(message),
                )
            }),
        );
        let body = column![
            container(header).id(HEADER_ID).width(Length::Fill),
            Scroll::new(ctx, anchored(modal.body))
                .id(BODY_ID)
                .height(Length::Fill),
        ]
        .spacing(chrome)
        .width(Length::Fill)
        .height(Length::Fill);
        let body = if modal.footer.is_empty() {
            body
        } else {
            body.push(
                container(ActionBar::new(ctx, Line::new(ctx, ""), modal.footer))
                    .id(FOOTER_ID)
                    .width(Length::Fill),
            )
        };
        let panel = container(body)
            .id(PANEL_ID)
            .width(Length::Fill)
            .height(Length::Fill)
            .max_width(width)
            .max_height(height)
            .padding(chrome)
            .clip(true)
            .style(theme::bordered(pal, pal.surface, PANEL_RADIUS));
        container(shadowed(panel, modal_shadow(pal.dark, 1.0), PANEL_RADIUS))
            .padding(chrome)
            .center(Length::Fill)
            .style(theme::flat(theme::alpha(pal.bg, 0.62)))
            .into()
    }
}

pub(crate) struct ListRow<'a> {
    ctx: Ctx,
    title: Line<'a>,
    actions: Vec<Action>,
    status: Option<(String, Color)>,
    meta: Option<String>,
    badge: Option<String>,
}

impl<'a> ListRow<'a> {
    pub(crate) fn new(
        ctx: Ctx,
        title: impl Into<String>,
        actions: impl IntoIterator<Item = Action>,
    ) -> Self {
        Self {
            ctx,
            title: Line::new(ctx, title).font(MEDIUM),
            actions: actions.into_iter().collect(),
            status: None,
            meta: None,
            badge: None,
        }
    }

    pub(crate) fn status(mut self, label: impl Into<String>, color: Color) -> Self {
        self.status = Some((label.into(), color));
        self
    }

    pub(crate) fn meta(mut self, label: impl Into<String>) -> Self {
        self.meta = Some(label.into());
        self
    }

    pub(crate) fn badge(mut self, label: impl Into<String>) -> Self {
        self.badge = Some(label.into());
        self
    }
}

impl<'a> From<ListRow<'a>> for Element<'a, Message> {
    fn from(list: ListRow<'a>) -> Self {
        let ctx = list.ctx;
        let pal = ctx.pal;
        let mut body = column![ActionBar::new(ctx, list.title, list.actions)]
            .spacing(Spacing::Xs.pixels())
            .width(Length::Fill);
        let has_details = list.status.is_some() || list.meta.is_some() || list.badge.is_some();
        let mut details = row![].spacing(Spacing::Sm.pixels()).align_y(iced::Center);
        if let Some((status, color)) = list.status {
            details = details
                .push(ctx.status_dot(color, 6.0, false))
                .push(Line::new(ctx, status).size(11.0).color(pal.muted));
        }
        if let Some(meta) = list.meta {
            details = details.push(para(ctx, meta, 11.0, pal.muted));
        }
        if let Some(badge) = list.badge {
            details = details.push(Space::new().width(Length::Fill)).push(
                container(Line::new(ctx, badge).size(11.0).color(pal.text))
                    .padding(Spacing::Xs.pixels())
                    .style(theme::pill(pal.raised, theme::R_SM)),
            );
        }
        if has_details {
            body = body.push(details.wrap());
        }
        container(body)
            .padding([Spacing::Sm.pixels(), Spacing::Md.pixels()])
            .width(Length::Fill)
            .style(theme::card(pal, theme::R_MD))
            .into()
    }
}
