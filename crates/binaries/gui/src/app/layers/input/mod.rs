//! Draws suspended surfaces without letting them receive input or focus.
use crate::prelude::*;

use iced::advanced::layout::Layout;
use iced::advanced::renderer;
use iced::advanced::widget;
use iced::advanced::{Clipboard, Shell, overlay};
use iced::{Element, Event, Rectangle, Vector, mouse};

use crate::ui::host::{Custom, Inner, Kids, Refs, host};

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
    host(
        Gate {
            active,
            key: id.map(Key::Layer),
        },
        vec![content],
    )
}

/// Preserves active input only while the widget represents the same item.
pub(crate) fn item_gate(content: Element<'_, Message>, key: String) -> Element<'_, Message> {
    host(
        Gate {
            active: true,
            key: Some(Key::Item(key)),
        },
        vec![content],
    )
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Key {
    Layer(LayerId),
    Item(String),
}

struct Gate {
    active: bool,
    key: Option<Key>,
}

impl Custom<Message> for Gate {
    type State = Option<Key>;

    fn state(&self) -> Option<Key> {
        self.key.clone()
    }

    fn reconcile(&self, owner: &mut Option<Key>) -> Inner {
        if *owner == self.key {
            return Inner::Keep;
        }
        owner.clone_from(&self.key);
        Inner::Reset
    }

    fn draw(
        &self,
        _: &Option<Key>,
        children: Refs<'_, '_, Message>,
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
        if let Some(child) = children.get(0) {
            child.draw(renderer, theme, style, layout, cursor, viewport);
        }
    }

    fn operate(
        &mut self,
        _: &mut Option<Key>,
        mut children: Kids<'_, '_, Message>,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        if self.active
            && let Some(mut child) = children.get(0)
        {
            child.operate(layout, renderer, operation);
        }
    }

    fn update(
        &mut self,
        _: &mut Option<Key>,
        mut children: Kids<'_, '_, Message>,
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
            && let Some(mut child) = children.get(0)
        {
            child.update(event, layout, cursor, renderer, clipboard, shell, viewport);
        }
    }

    fn mouse_interaction(
        &self,
        _: &Option<Key>,
        children: Refs<'_, '_, Message>,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if self.active
            && let Some(child) = children.get(0)
        {
            child.mouse_interaction(layout, cursor, viewport, renderer)
        } else {
            mouse::Interaction::None
        }
    }

    fn overlay<'b>(
        &'b mut self,
        _: &'b mut Option<Key>,
        children: Kids<'b, '_, Message>,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        if !self.active {
            return None;
        }
        children
            .into_iter()
            .next()?
            .overlay(layout, renderer, viewport, translation)
    }
}

#[cfg(test)]
mod tests;
