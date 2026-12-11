//! Focus placement in a wizard body.
use crate::prelude::*;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::operation::Focusable;
use iced::advanced::widget::{self, Tree};
use iced::advanced::{Clipboard, Shell, Widget, overlay};
use iced::{Element, Event, Length, Rectangle, Size, Vector, mouse};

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
