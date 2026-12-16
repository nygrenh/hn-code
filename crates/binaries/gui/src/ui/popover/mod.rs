//! Content floating next to an anchor, with an arrow pointing back at it.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget;
use iced::advanced::{Clipboard, Renderer as _, Shell, overlay};
use iced::keyboard::{self, Key, key::Named};
use iced::{Color, Element, Event, Length, Point, Rectangle, Shadow, Size, Vector, mouse, touch};

use crate::app::Message;
use crate::theme::{Elevation, HAIRLINE, Radius};

use super::host::{Child, Custom, Kids, host};
use super::{Ctx, Spacing, paint_shadow};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Side {
    /// Above the anchor, for controls near the bottom edge.
    #[default]
    Above,
    Below,
}

/// An anchor that shows `content` beside itself while it has some.
pub(crate) struct Popover<'a> {
    anchor: Element<'a, Message>,
    content: Option<Element<'a, Message>>,
    float: Float,
}

#[derive(Clone)]
struct Float {
    side: Side,
    dismiss: Message,
    look: Look,
}

#[derive(Clone, Copy)]
struct Look {
    arrow: f32,
    gap: f32,
    radius: f32,
    shadow: Shadow,
    fill: Color,
    border: Color,
}

impl<'a> Popover<'a> {
    /// `dismiss` is sent on Escape or a press outside the content and anchor.
    pub(crate) fn new(
        ctx: Ctx,
        anchor: impl Into<Element<'a, Message>>,
        content: Option<Element<'a, Message>>,
        dismiss: Message,
    ) -> Self {
        Self {
            anchor: anchor.into(),
            content,
            float: Float {
                side: Side::Above,
                dismiss,
                look: Look {
                    arrow: ctx.space(Spacing::Sm),
                    gap: ctx.space(Spacing::Xxs),
                    radius: ctx.radius(Radius::Lg),
                    shadow: ctx.elevation(Elevation::Overlay),
                    fill: ctx.pal.raised,
                    border: ctx.pal.border_strong,
                },
            },
        }
    }

    pub(crate) const fn side(mut self, side: Side) -> Self {
        self.float.side = side;
        self
    }
}

impl<'a> From<Popover<'a>> for Element<'a, Message> {
    fn from(popover: Popover<'a>) -> Self {
        let children = std::iter::once(popover.anchor)
            .chain(popover.content)
            .collect();
        host(popover.float, children)
    }
}

impl Custom<Message> for Float {
    type State = ();

    fn state(&self) {}

    fn overlay<'b>(
        &'b mut self,
        (): &'b mut (),
        children: Kids<'b, '_, Message>,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        let mut children = children.into_iter();
        let anchor = children.next()?;
        match children.next() {
            Some(content) => Some(overlay::Element::new(Box::new(Floating {
                content,
                anchor: layout.bounds() + translation,
                float: self.clone(),
            }))),
            None => anchor.overlay(layout, renderer, viewport, translation),
        }
    }
}

struct Floating<'a, 'b> {
    content: Child<'b, 'a, Message>,
    anchor: Rectangle,
    float: Float,
}

/// Top-left of a `size` box beside `anchor`, flipped or shifted to stay in `window`.
pub(super) fn place(
    anchor: Rectangle,
    size: Size,
    window: Size,
    side: Side,
    offset: f32,
) -> (Point, Side) {
    let above = anchor.y - offset - size.height;
    let below = anchor.y + anchor.height + offset;
    let fits_above = above >= 0.0;
    let fits_below = below + size.height <= window.height;
    let side = match side {
        Side::Above if !fits_above && fits_below => Side::Below,
        Side::Below if !fits_below && fits_above => Side::Above,
        side => side,
    };
    let y = match side {
        Side::Above => above,
        Side::Below => below,
    };
    let x = anchor.center_x() - size.width / 2.0;
    let point = Point::new(
        x.min(window.width - size.width - offset).max(offset),
        y.min(window.height - size.height).max(0.0),
    );
    (point, side)
}

impl overlay::Overlay<Message, iced::Theme, iced::Renderer> for Floating<'_, '_> {
    fn layout(&mut self, renderer: &iced::Renderer, window: Size) -> layout::Node {
        let look = self.float.look;
        let offset = look.arrow + look.gap;
        let room = Size::new((window.width - offset * 2.0).max(0.0), window.height);
        let limits = layout::Limits::new(Size::ZERO, room);
        let node = self.content.layout(renderer, &limits);
        let (point, _) = place(self.anchor, node.size(), window, self.float.side, offset);
        node.move_to(point)
    }

    fn draw(
        &self,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
    ) {
        let bounds = layout.bounds();
        let look = self.float.look;
        paint_shadow(renderer, bounds, look.radius, look.shadow);
        self.content
            .draw(renderer, theme, style, layout, cursor, &bounds);
        let below = bounds.y >= self.anchor.y;
        let half = look.arrow;
        let tip = self
            .anchor
            .center_x()
            .clamp(bounds.x + half * 2.0, bounds.x + bounds.width - half * 2.0);
        // A layer keeps the arrow over the content's text and border.
        let area = Rectangle {
            x: tip - half,
            y: if below {
                bounds.y - half
            } else {
                bounds.y + bounds.height - HAIRLINE
            },
            width: double(half),
            height: half + HAIRLINE,
        };
        renderer.with_layer(area, |renderer| arrow(renderer, area, below, look));
    }

    fn operate(
        &mut self,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        self.content.operate(layout, renderer, operation);
    }

    fn update(
        &mut self,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
    ) {
        let bounds = layout.bounds();
        self.content
            .update(event, layout, cursor, renderer, clipboard, shell, &bounds);
        if shell.is_event_captured() {
            return;
        }
        let outside = matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(_))
                | Event::Touch(touch::Event::FingerPressed { .. })
        ) && !cursor.is_over(bounds)
            && !cursor.is_over(self.anchor);
        let escape = matches!(
            event,
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(Named::Escape),
                ..
            })
        );
        if outside || escape {
            shell.publish(self.float.dismiss.clone());
            shell.capture_event();
        }
    }

    fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let bounds = layout.bounds();
        let interaction = self
            .content
            .mouse_interaction(layout, cursor, &bounds, renderer);
        if interaction == mouse::Interaction::None && cursor.is_over(bounds) {
            mouse::Interaction::Idle
        } else {
            interaction
        }
    }
}

fn double(length: f32) -> f32 {
    length + length
}

/// A triangle of one-pixel rows: the border's outline around the panel's fill.
fn arrow(renderer: &mut iced::Renderer, area: Rectangle, up: bool, look: Look) {
    let half = look.arrow;
    let center = area.x + half;
    let mut row = 0.0;
    while row < half {
        // Rows count from the point towards the panel.
        let y = if up {
            area.y + row
        } else {
            area.y + area.height - row - 1.0
        };
        for (width, color) in [(row + 1.0, look.border), (row, look.fill)] {
            renderer.fill_quad(
                Quad {
                    bounds: Rectangle {
                        x: center - width,
                        y,
                        width: double(width),
                        height: HAIRLINE,
                    },
                    ..Quad::default()
                },
                color,
            );
        }
        row += 1.0;
    }
    // Covers the panel border where the arrow meets it.
    let join = if up { area.y + half } else { area.y };
    renderer.fill_quad(
        Quad {
            bounds: Rectangle {
                x: center - half + 1.0,
                y: join,
                width: double(half - HAIRLINE),
                height: HAIRLINE,
            },
            ..Quad::default()
        },
        look.fill,
    );
}

#[cfg(test)]
mod tests;
