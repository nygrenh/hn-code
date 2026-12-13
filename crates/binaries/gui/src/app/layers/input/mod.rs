//! Draws suspended surfaces without letting them receive input or focus.
use crate::prelude::*;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{self, Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget, overlay};
use iced::{Element, Event, Length, Rectangle, Size, Vector, mouse};

use super::super::{CommandId, Message};
use super::LayerId;

pub(crate) fn gate(content: Element<'_, Message>, active: bool) -> Element<'_, Message> {
    mounted_gate(content, active, None)
}

pub(in crate::app) fn mounted_gate(
    content: Element<'_, Message>,
    active: bool,
    id: Option<LayerId>,
) -> Element<'_, Message> {
    Element::new(Gate {
        content,
        active,
        key: id.map(Key::Layer),
    })
}

/// Preserves active input only while the widget represents the same item.
pub(crate) fn item_gate(content: Element<'_, Message>, key: String) -> Element<'_, Message> {
    Element::new(Gate {
        content,
        active: true,
        key: Some(Key::Item(key)),
    })
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Key {
    Layer(LayerId),
    Item(String),
}

struct Gate<'a> {
    content: Element<'a, Message>,
    active: bool,
    key: Option<Key>,
}

impl Widget<Message, iced::Theme, iced::Renderer> for Gate<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Option<Key>>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(self.key.clone())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        if tree.tag != self.tag() {
            // KeyedColumn may diff a stable key directly across widget types.
            *tree = Tree {
                tag: self.tag(),
                state: self.state(),
                children: self.children(),
            };
            return;
        }
        let owner = tree.state.downcast_mut::<Option<Key>>();
        if *owner == self.key {
            tree.diff_children(std::slice::from_ref(&self.content));
        } else {
            *owner = self.key.clone();
            tree.children = self.children();
        }
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        tree.children.first_mut().map_or_else(
            || layout::Node::new(Size::ZERO),
            |child| self.content.as_widget_mut().layout(child, renderer, limits),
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
        let cursor = if self.active {
            cursor
        } else {
            mouse::Cursor::Unavailable
        };
        if let Some(child) = tree.children.first() {
            self.content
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
        if self.active
            && let Some(child) = tree.children.first_mut()
        {
            self.content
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
        if let Event::Keyboard(iced::keyboard::Event::KeyPressed { key, modifiers, .. }) = event
            && CommandId::from_key(key.as_ref(), *modifiers).is_some()
        {
            return;
        }
        if (self.active
            || matches!(
                event,
                Event::Window(iced::window::Event::RedrawRequested(_))
            ))
            && let Some(child) = tree.children.first_mut()
        {
            self.content.as_widget_mut().update(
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
        if self.active
            && let Some(child) = tree.children.first()
        {
            self.content
                .as_widget()
                .mouse_interaction(child, layout, cursor, viewport, renderer)
        } else {
            mouse::Interaction::None
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        if !self.active {
            return None;
        }
        self.content.as_widget_mut().overlay(
            tree.children.first_mut()?,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

#[cfg(test)]
mod tests;
