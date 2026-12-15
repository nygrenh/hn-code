//! Horizontal scroll that leaves vertical wheel movement to the surrounding scroll.
use crate::prelude::*;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{self, Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget, overlay};
use iced::widget::{container, scrollable};
use iced::{Element, Event, Length, Rectangle, Size, Vector, keyboard, mouse};

use crate::app::Message;

use super::super::{Ctx, Spacing};

struct Sideways<'a>(Element<'a, Message>);

#[derive(Default)]
struct State {
    shift: bool,
}

/// Whether a wheel movement belongs to the outer scroll.
fn vertical(delta: mouse::ScrollDelta, shift: bool) -> bool {
    let (mouse::ScrollDelta::Lines { x, y } | mouse::ScrollDelta::Pixels { x, y }) = delta;
    !shift && y.abs() >= x.abs()
}

impl Widget<Message, iced::Theme, iced::Renderer> for Sideways<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.0)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.0));
    }

    fn size(&self) -> Size<Length> {
        self.0.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        match tree.children.first_mut() {
            Some(child) => self.0.as_widget_mut().layout(child, renderer, limits),
            None => layout::Node::new(Size::ZERO),
        }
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
        if let Some(child) = tree.children.first() {
            self.0
                .as_widget()
                .draw(child, renderer, theme, style, layout, cursor, viewport);
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        if let Some(child) = tree.children.first_mut() {
            self.0
                .as_widget_mut()
                .operate(child, layout, renderer, operation);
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
        let state = tree.state.downcast_mut::<State>();
        match event {
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                state.shift = modifiers.shift();
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta })
                if vertical(*delta, state.shift) =>
            {
                return;
            }
            _ => {}
        }
        if let Some(child) = tree.children.first_mut() {
            self.0.as_widget_mut().update(
                child, event, layout, cursor, renderer, clipboard, shell, viewport,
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
            .map_or_else(Default::default, |child| {
                self.0
                    .as_widget()
                    .mouse_interaction(child, layout, cursor, viewport, renderer)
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
        self.0.as_widget_mut().overlay(
            tree.children.first_mut()?,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "implements the shared sideways scroll"
)]
pub(super) fn scroll<'a>(ctx: Ctx, body: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    let bar = scrollable::Scrollbar::new()
        .width(ctx.space(Spacing::Sm))
        .scroller_width(ctx.space(Spacing::Sm));
    let content = scrollable(container(body))
        .direction(scrollable::Direction::Horizontal(bar))
        .width(Length::Fill)
        .style(crate::theme::scrollbar(ctx.pal));
    Element::new(Sideways(content.into()))
}

#[cfg(test)]
mod tests {
    use crate::prelude::*;

    use super::*;

    #[test]
    fn only_sideways_movement_reaches_the_block() {
        let lines = |x, y| mouse::ScrollDelta::Lines { x, y };
        assert!(vertical(lines(0.0, -1.0), false));
        assert!(!vertical(lines(-1.0, 0.0), false));
        assert!(!vertical(lines(0.0, -1.0), true));
    }
}
