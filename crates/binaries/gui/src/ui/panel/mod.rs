//! Panel chrome and list rows.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{Space, column, container, row};
use iced::{Color, Element, Length};

use crate::app::Message;
use crate::icons::Icon;
use crate::theme::{self, Control, Elevation, Radius, Type};
use crate::wizard::anchored;

use super::{
    Action, ActionBar, ActionKind, ActionState, Ctx, Line, MEDIUM, Scroll, SizeClass, Spacing, Tip,
    para, shadowed,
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
            SizeClass::Compact => ctx.space(Spacing::Md),
            SizeClass::Medium | SizeClass::Wide => ctx.space(Spacing::Lg),
        };
        let header = ActionBar::new(
            ctx,
            Line::new(ctx, modal.title).font(MEDIUM).size(Type::Heading),
            modal.dismiss.map(|message| {
                Action::icon_only(
                    Icon::X,
                    Tip::new("Close"),
                    ActionKind::Ghost,
                    ActionState::Enabled(message),
                )
            }),
        );
        // The panel hugs its content; the body scrolls only past the room left by header and footer.
        let room = ctx.scaled(height).min(ctx.viewport_height - 2.0 * chrome);
        let bands = ctx.control(Control::Lg) * 2.0 + chrome * 4.0;
        let body = column![
            container(header).id(HEADER_ID).width(Length::Fill),
            Scroll::new(ctx, anchored(modal.body))
                .id(BODY_ID)
                .gutter()
                .max_height((room - bands).max(0.0)),
        ]
        .spacing(chrome)
        .width(Length::Fill);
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
            .max_width(ctx.scaled(width))
            .max_height(ctx.scaled(height))
            .padding(chrome)
            .clip(true)
            .style(theme::bordered(pal, pal.surface, ctx.radius(Radius::Xl)));
        container(shadowed(
            panel,
            ctx.elevation(Elevation::Modal),
            ctx.radius(Radius::Xl),
        ))
        .padding(chrome)
        .center(Length::Fill)
        .style(theme::flat(pal.scrim()))
        .into()
    }
}

pub(crate) struct ListRow<'a> {
    ctx: Ctx,
    title: Line<'a>,
    full_title: Option<String>,
    actions: Vec<Action>,
    status: Option<(String, Color)>,
    meta: Option<String>,
    badge: Option<String>,
}

/// Graphemes of a wrapped title kept before it is cut with an ellipsis.
const WRAPPED_TITLE_MAX: usize = 80;

fn wrapped_title(title: &str) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    let mut graphemes = title.graphemes(true);
    let mut kept: String = graphemes.by_ref().take(WRAPPED_TITLE_MAX).collect();
    if graphemes.next().is_some() {
        kept.push('…');
    }
    kept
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
            full_title: None,
            actions: actions.into_iter().collect(),
            status: None,
            meta: None,
            badge: None,
        }
    }

    /// Wraps the title over several lines above the actions instead of cutting it to one.
    pub(crate) fn full_title(mut self, title: &str) -> Self {
        self.full_title = Some(wrapped_title(title));
        self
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
        let mut body = column![]
            .spacing(ctx.space(Spacing::Xxs))
            .width(Length::Fill);
        body = match list.full_title {
            Some(title) => body
                .push(para(ctx, title, Type::Body, pal.text).font(MEDIUM))
                .push(ActionBar::new(ctx, Line::new(ctx, ""), list.actions)),
            None => body.push(ActionBar::new(ctx, list.title, list.actions)),
        };
        let has_details = list.status.is_some() || list.meta.is_some() || list.badge.is_some();
        let mut details = row![].spacing(ctx.space(Spacing::Sm)).align_y(iced::Center);
        if let Some((status, color)) = list.status {
            details = details
                .push(ctx.status_dot(color, Control::Dot, false))
                .push(Line::new(ctx, status).size(Type::Caption).color(pal.muted));
        }
        if let Some(meta) = list.meta {
            details = details.push(para(ctx, meta, Type::Caption, pal.muted));
        }
        if let Some(badge) = list.badge {
            details = details.push(Space::new().width(Length::Fill)).push(
                container(Line::new(ctx, badge).size(Type::Caption).color(pal.text))
                    .padding(ctx.space(Spacing::Xxs))
                    .style(theme::pill(pal.raised, ctx.radius(Radius::Sm))),
            );
        }
        if has_details {
            body = body.push(details.wrap());
        }
        container(body)
            .padding([ctx.space(Spacing::Sm), ctx.space(Spacing::Md)])
            .width(Length::Fill)
            .style(theme::card(pal, ctx.radius(Radius::Md)))
            .into()
    }
}

#[cfg(test)]
mod title_tests {
    use crate::prelude::*;

    use super::{WRAPPED_TITLE_MAX, wrapped_title};

    #[test]
    fn wrapped_titles_keep_a_normal_name_whole_and_cut_an_extreme_one() {
        assert_eq!(
            wrapped_title("Fix subtraction bug breaking test_add in calc.py"),
            "Fix subtraction bug breaking test_add in calc.py"
        );
        let long = "e\u{301}".repeat(WRAPPED_TITLE_MAX + 5);
        let cut = wrapped_title(&long);
        assert!(cut.ends_with('…'));
        assert_eq!(cut.chars().count(), WRAPPED_TITLE_MAX * 2 + 1);
    }
}
