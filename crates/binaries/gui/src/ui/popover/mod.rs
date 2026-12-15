//! Content floating next to an anchor, with an arrow pointing back at it.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::{self, Tree};
use iced::advanced::{Clipboard, Renderer as _, Shell, Widget, overlay};
use iced::keyboard::{self, Key, key::Named};
use iced::{Color, Element, Event, Length, Point, Rectangle, Shadow, Size, Vector, mouse, touch};

use crate::app::Message;
use crate::theme::{Elevation, HAIRLINE, Radius};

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
        }
    }

    pub(crate) const fn side(mut self, side: Side) -> Self {
        self.side = side;
        self
    }
}

impl<'a> From<Popover<'a>> for Element<'a, Message> {
    fn from(popover: Popover<'a>) -> Self {
        Self::new(popover)
    }
}

impl Widget<Message, iced::Theme, iced::Renderer> for Popover<'_> {
    fn children(&self) -> Vec<Tree> {
        std::iter::once(Tree::new(&self.anchor))
            .chain(self.content.iter().map(Tree::new))
            .collect()
    }

    fn diff(&self, tree: &mut Tree) {
        let children: Vec<_> = std::iter::once(&self.anchor)
            .chain(self.content.iter())
            .map(Element::as_widget)
            .collect();
        tree.diff_children_custom(
            &children,
            |tree, widget| tree.diff(*widget),
            |widget| Tree::new(*widget),
        );
    }

    fn size(&self) -> Size<Length> {
        self.anchor.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        tree.children.first_mut().map_or_else(
            || layout::Node::new(Size::ZERO),
            |state| self.anchor.as_widget_mut().layout(state, renderer, limits),
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        if let Some(state) = tree.children.first() {
            self.anchor
                .as_widget()
                .draw(state, renderer, theme, style, layout, cursor, viewport);
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        if let Some(state) = tree.children.first_mut() {
            self.anchor
                .as_widget_mut()
                .operate(state, layout, renderer, operation);
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if let Some(state) = tree.children.first_mut() {
            self.anchor.as_widget_mut().update(
                state, event, layout, cursor, renderer, clipboard, shell, viewport,
            );
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        tree.children
            .first()
            .map_or(mouse::Interaction::None, |state| {
                self.anchor
                    .as_widget()
                    .mouse_interaction(state, layout, cursor, viewport, renderer)
            })
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        let (anchor_tree, rest) = tree.children.split_first_mut()?;
        match (self.content.as_mut(), rest.first_mut()) {
            (Some(content), Some(tree)) => Some(overlay::Element::new(Box::new(Floating {
                content,
                tree,
                anchor: layout.bounds() + translation,
                side: self.side,
                dismiss: self.dismiss.clone(),
                look: self.look,
            }))),
            _ => self.anchor.as_widget_mut().overlay(
                anchor_tree,
                layout,
                renderer,
                viewport,
                translation,
            ),
        }
    }
}

struct Floating<'a, 'b> {
    content: &'b mut Element<'a, Message>,
    tree: &'b mut Tree,
    anchor: Rectangle,
    side: Side,
    dismiss: Message,
    look: Look,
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
        let offset = self.look.arrow + self.look.gap;
        let room = Size::new((window.width - offset * 2.0).max(0.0), window.height);
        let limits = layout::Limits::new(Size::ZERO, room);
        let node = self
            .content
            .as_widget_mut()
            .layout(self.tree, renderer, &limits);
        let (point, _) = place(self.anchor, node.size(), window, self.side, offset);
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
        paint_shadow(renderer, bounds, self.look.radius, self.look.shadow);
        self.content
            .as_widget()
            .draw(self.tree, renderer, theme, style, layout, cursor, &bounds);
        let below = bounds.y >= self.anchor.y;
        let half = self.look.arrow;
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
        renderer.with_layer(area, |renderer| arrow(renderer, area, below, self.look));
    }

    fn operate(
        &mut self,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(self.tree, layout, renderer, operation);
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
        self.content.as_widget_mut().update(
            self.tree, event, layout, cursor, renderer, clipboard, shell, &bounds,
        );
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
            shell.publish(self.dismiss.clone());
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
            .as_widget()
            .mouse_interaction(self.tree, layout, cursor, &bounds, renderer);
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
