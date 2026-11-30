//! A keyboard-focusable wrapper for choice cards: Tab and the arrow keys
//! (which the wizard maps to focus moves) reach it, a ring shows where it is,
//! and Space or Enter picks it.
use crate::prelude::*;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::operation::Focusable;
use iced::advanced::widget::{self, Tree, tree};
use iced::advanced::{Clipboard, Renderer as _, Shell, Widget, overlay};
use iced::keyboard::{self, Key, key::Named};
use iced::{Border, Color, Element, Event, Length, Rectangle, Size, Vector, mouse};

/// Wraps `content`; a pick publishes `pick`.
pub(crate) struct FocusCard<'a, M> {
    content: Element<'a, M>,
    pick: M,
    ring: Color,
}

/// Focus state of a card.
#[derive(Clone, Copy, Debug, Default)]
struct State {
    focused: bool,
}

impl Focusable for State {
    fn is_focused(&self) -> bool {
        self.focused
    }

    fn focus(&mut self) {
        self.focused = true;
    }

    fn unfocus(&mut self) {
        self.focused = false;
    }
}

/// `content` that takes keyboard focus and publishes `pick` on Space or Enter.
pub(crate) fn focus_card<'a, M>(
    content: impl Into<Element<'a, M>>,
    pick: M,
    ring: Color,
) -> FocusCard<'a, M> {
    FocusCard {
        content: content.into(),
        pick,
        ring,
    }
}

impl<M: Clone> Widget<M, iced::Theme, iced::Renderer> for FocusCard<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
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
        let Some(child) = tree.children.first_mut() else {
            return layout::Node::new(Size::ZERO);
        };
        let node = self.content.as_widget_mut().layout(child, renderer, limits);
        layout::Node::with_children(node.size(), vec![node])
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
        let (Some(child), Some(state)) = (layout.children().next(), tree.children.first()) else {
            return;
        };
        self.content
            .as_widget()
            .draw(state, renderer, theme, style, child, cursor, viewport);
        if tree.state.downcast_ref::<State>().focused {
            renderer.fill_quad(
                Quad {
                    bounds: layout.bounds().expand(2.0),
                    border: Border {
                        color: self.ring,
                        width: 2.0,
                        radius: 10.0.into(),
                    },
                    ..Quad::default()
                },
                Color::TRANSPARENT,
            );
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        operation.focusable(None, layout.bounds(), tree.state.downcast_mut::<State>());
        if let (Some(child), Some(state)) = (layout.children().next(), tree.children.first_mut()) {
            self.content
                .as_widget_mut()
                .operate(state, child, renderer, operation);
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
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(_)) => {
                state.focused = cursor.is_over(layout.bounds());
            }
            Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) if state.focused => {
                if matches!(key.as_ref(), Key::Named(Named::Space | Named::Enter)) {
                    shell.publish(self.pick.clone());
                    if matches!(key.as_ref(), Key::Named(Named::Space)) {
                        shell.capture_event();
                    }
                }
            }
            _ => {}
        }
        if let (Some(child), Some(inner)) = (layout.children().next(), tree.children.first_mut()) {
            self.content.as_widget_mut().update(
                inner, event, child, cursor, renderer, clipboard, shell, viewport,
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
        let (Some(child), Some(state)) = (layout.children().next(), tree.children.first()) else {
            return mouse::Interaction::None;
        };
        self.content
            .as_widget()
            .mouse_interaction(state, child, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, iced::Theme, iced::Renderer>> {
        let child = layout.children().next()?;
        let state = tree.children.first_mut()?;
        self.content
            .as_widget_mut()
            .overlay(state, child, renderer, viewport, translation)
    }
}

impl<'a, M: Clone + 'a> From<FocusCard<'a, M>> for Element<'a, M> {
    fn from(card: FocusCard<'a, M>) -> Self {
        Element::new(card)
    }
}

/// Marks where a wizard's body starts in the widget tree.
#[derive(Debug)]
struct Anchor;

/// Wraps `content` so [`focus_first`] can find the wizard under any other
/// focusable widget (sidebar search, composer) the window holds.
pub(crate) struct Anchored<'a, M> {
    content: Element<'a, M>,
}

pub(crate) fn anchored<'a, M>(content: impl Into<Element<'a, M>>) -> Anchored<'a, M> {
    Anchored {
        content: content.into(),
    }
}

impl<M> Widget<M, iced::Theme, iced::Renderer> for Anchored<'_, M> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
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
        let Some(child) = tree.children.first_mut() else {
            return layout::Node::new(Size::ZERO);
        };
        let node = self.content.as_widget_mut().layout(child, renderer, limits);
        layout::Node::with_children(node.size(), vec![node])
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
        if let (Some(child), Some(state)) = (layout.children().next(), tree.children.first()) {
            self.content
                .as_widget()
                .draw(state, renderer, theme, style, child, cursor, viewport);
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        operation.custom(None, layout.bounds(), &mut Anchor);
        if let (Some(child), Some(state)) = (layout.children().next(), tree.children.first_mut()) {
            self.content
                .as_widget_mut()
                .operate(state, child, renderer, operation);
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
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        if let (Some(child), Some(inner)) = (layout.children().next(), tree.children.first_mut()) {
            self.content.as_widget_mut().update(
                inner, event, child, cursor, renderer, clipboard, shell, viewport,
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
        let (Some(child), Some(state)) = (layout.children().next(), tree.children.first()) else {
            return mouse::Interaction::None;
        };
        self.content
            .as_widget()
            .mouse_interaction(state, child, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, iced::Theme, iced::Renderer>> {
        let child = layout.children().next()?;
        let state = tree.children.first_mut()?;
        self.content
            .as_widget_mut()
            .overlay(state, child, renderer, viewport, translation)
    }
}

impl<'a, M: 'a> From<Anchored<'a, M>> for Element<'a, M> {
    fn from(anchored: Anchored<'a, M>) -> Self {
        Element::new(anchored)
    }
}

/// Focuses the first focusable widget after the anchor and unfocuses every
/// other; without an anchor it only unfocuses.
struct FocusAfterAnchor {
    seen: bool,
    done: bool,
}

impl widget::Operation<()> for FocusAfterAnchor {
    fn custom(
        &mut self,
        _id: Option<&widget::Id>,
        _bounds: Rectangle,
        state: &mut dyn std::any::Any,
    ) {
        if state.is::<Anchor>() {
            self.seen = true;
        }
    }

    fn focusable(
        &mut self,
        _id: Option<&widget::Id>,
        _bounds: Rectangle,
        state: &mut dyn Focusable,
    ) {
        if self.seen && !self.done {
            self.done = true;
            state.focus();
        } else {
            state.unfocus();
        }
    }

    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn widget::Operation<()>)) {
        operate(self);
    }
}

/// Focuses the first field of the wizard on screen, whatever else holds focus.
pub(crate) fn focus_first<M: Send + 'static>() -> iced::Task<M> {
    iced::advanced::widget::operate(FocusAfterAnchor {
        seen: false,
        done: false,
    })
    .discard()
}
