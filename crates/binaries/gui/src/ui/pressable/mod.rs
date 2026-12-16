//! A focusable, pressable surface around arbitrary content.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::button;
use iced::{Background, Border, Color, Element, Length, Padding};

use crate::app::Message;
use crate::theme::HAIRLINE;

use super::action::{Focus, Ring};
use super::{ActionState, Ctx, Spot, Tip};

/// How a surface paints at rest and under the pointer.
#[derive(Clone, Copy, Debug)]
pub(super) struct Face {
    pub(super) background: Option<Color>,
    pub(super) hover: Color,
    pub(super) border: Color,
    pub(super) radius: f32,
    /// The colour around the surface, for the focus ring.
    pub(super) under: Color,
}

pub(super) struct Pressable {
    pub(super) label: String,
    pub(super) state: ActionState,
    pub(super) face: Face,
    pub(super) width: Length,
    pub(super) padding: Padding,
}

impl Pressable {
    pub(super) fn view<'a>(
        self,
        ctx: Ctx,
        content: impl Into<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        self.view_as(ctx, content, None)
    }

    /// Like [`Self::view`], with an id that keyboard focus can target.
    pub(super) fn view_as<'a>(
        self,
        ctx: Ctx,
        content: impl Into<Element<'a, Message>>,
        id: Option<iced::advanced::widget::Id>,
    ) -> Element<'a, Message> {
        self.view_at(ctx, content, id, None)
    }

    /// Like [`Self::view_as`], recording where the surface is drawn in `spot`.
    #[expect(
        clippy::disallowed_methods,
        reason = "implements focusable rows and chips"
    )]
    pub(super) fn view_at<'a>(
        self,
        ctx: Ctx,
        content: impl Into<Element<'a, Message>>,
        id: Option<iced::advanced::widget::Id>,
        spot: Option<Spot>,
    ) -> Element<'a, Message> {
        let face = self.face;
        let (press, tip) = match self.state {
            ActionState::Enabled(press) => (Some(press), None),
            ActionState::Disabled(reason) => (None, Some(Tip::from_wording(&reason))),
            ActionState::Pending => (None, Some(Tip::new("Waiting for confirmation"))),
        };
        let control = button(content)
            .width(self.width)
            .padding(self.padding)
            .clip(true)
            .style(move |_, status| {
                let hot = matches!(status, button::Status::Hovered | button::Status::Pressed);
                let background = if hot {
                    Some(face.hover)
                } else {
                    face.background
                };
                button::Style {
                    background: background.map(Background::Color),
                    border: Border {
                        color: face.border,
                        width: if face.border == Color::TRANSPARENT {
                            0.0
                        } else {
                            HAIRLINE
                        },
                        radius: face.radius.into(),
                    },
                    ..button::Style::default()
                }
            })
            .on_press_maybe(press.clone());
        let ring = Ring::on(face.under, ctx.pal.text);
        let mut focus = Focus::new(control.into(), press, ring, face.radius, id, self.label);
        if let Some(spot) = spot {
            focus = focus.mark(spot);
        }
        let focus = Element::from(focus);
        match tip {
            Some(tip) => tip.wrap(ctx, focus),
            None => focus,
        }
    }
}
