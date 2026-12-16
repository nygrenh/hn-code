//! A widget's children, each handed out together with its own state.
#![expect(
    clippy::disallowed_types,
    reason = "pairs each child element with its tree"
)]
use crate::prelude::*;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{self, Tree};
use iced::advanced::{Clipboard, Shell, overlay};
use iced::{Element, Event, Length, Rectangle, Size, Vector, mouse};

/// Children that can be changed.
pub(crate) struct Kids<'c, 'a, M> {
    elements: &'c mut [Element<'a, M>],
    trees: &'c mut [Tree],
}

impl<M> std::fmt::Debug for Kids<'_, '_, M> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Kids")
            .field("len", &self.elements.len())
            .finish()
    }
}

impl<'c, 'a, M> Kids<'c, 'a, M> {
    pub(super) fn new(elements: &'c mut [Element<'a, M>], trees: &'c mut [Tree]) -> Self {
        Self { elements, trees }
    }

    pub(crate) fn get(&mut self, index: usize) -> Option<Child<'_, 'a, M>> {
        Some(Child {
            element: self.elements.get_mut(index)?,
            tree: self.trees.get_mut(index)?,
        })
    }

    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = Child<'_, 'a, M>> {
        Kids::new(self.elements, self.trees).into_iter()
    }
}

impl<'c, 'a, M> IntoIterator for Kids<'c, 'a, M> {
    type Item = Child<'c, 'a, M>;
    type IntoIter = std::iter::Map<
        std::iter::Zip<std::slice::IterMut<'c, Element<'a, M>>, std::slice::IterMut<'c, Tree>>,
        fn((&'c mut Element<'a, M>, &'c mut Tree)) -> Child<'c, 'a, M>,
    >;

    fn into_iter(self) -> Self::IntoIter {
        self.elements
            .iter_mut()
            .zip(self.trees.iter_mut())
            .map(|(element, tree)| Child { element, tree })
    }
}

/// One child and its state.
pub(crate) struct Child<'c, 'a, M> {
    element: &'c mut Element<'a, M>,
    tree: &'c mut Tree,
}

impl<M> std::fmt::Debug for Child<'_, '_, M> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Child")
    }
}

impl<'c, 'a, M> Child<'c, 'a, M> {
    /// Swaps the element, keeping the state if the new one is the same widget.
    pub(crate) fn replace(&mut self, element: Element<'a, M>) {
        *self.element = element;
        self.tree.diff(self.element.as_widget());
    }

    /// Starts the child over with fresh state.
    pub(crate) fn reset(&mut self) {
        *self.tree = Tree::new(self.element.as_widget());
    }

    pub(crate) fn layout(
        &mut self,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.element
            .as_widget_mut()
            .layout(self.tree, renderer, limits)
    }

    pub(crate) fn draw(
        &self,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.element
            .as_widget()
            .draw(self.tree, renderer, theme, style, layout, cursor, viewport);
    }

    pub(crate) fn operate(
        &mut self,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        self.element
            .as_widget_mut()
            .operate(self.tree, layout, renderer, operation);
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors the iced Widget::update signature"
    )]
    pub(crate) fn update(
        &mut self,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        self.element.as_widget_mut().update(
            self.tree, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
    }

    pub(crate) fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.element
            .as_widget()
            .mouse_interaction(self.tree, layout, cursor, viewport, renderer)
    }

    pub(crate) fn overlay(
        self,
        layout: Layout<'c>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'c, M, iced::Theme, iced::Renderer>> {
        self.element
            .as_widget_mut()
            .overlay(self.tree, layout, renderer, viewport, translation)
    }
}

/// Read-only children. Sizing happens without state, so `trees` may be empty.
pub(crate) struct Refs<'c, 'a, M> {
    elements: &'c [Element<'a, M>],
    trees: &'c [Tree],
}

impl<M> Clone for Refs<'_, '_, M> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<M> Copy for Refs<'_, '_, M> {}

impl<M> std::fmt::Debug for Refs<'_, '_, M> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Refs")
            .field("len", &self.elements.len())
            .finish()
    }
}

impl<'c, 'a, M> Refs<'c, 'a, M> {
    pub(super) fn new(elements: &'c [Element<'a, M>], trees: &'c [Tree]) -> Self {
        Self { elements, trees }
    }

    pub(crate) fn get(self, index: usize) -> Option<ChildRef<'c, 'a, M>> {
        Some(ChildRef {
            element: self.elements.get(index)?,
            tree: self.trees.get(index),
        })
    }

    pub(crate) fn iter(self) -> impl Iterator<Item = ChildRef<'c, 'a, M>> {
        (0..self.elements.len()).filter_map(move |index| self.get(index))
    }
}

/// One read-only child.
pub(crate) struct ChildRef<'c, 'a, M> {
    element: &'c Element<'a, M>,
    tree: Option<&'c Tree>,
}

impl<M> std::fmt::Debug for ChildRef<'_, '_, M> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ChildRef")
    }
}

impl<M> ChildRef<'_, '_, M> {
    pub(crate) fn size(self) -> Size<Length> {
        self.element.as_widget().size()
    }

    pub(crate) fn size_hint(&self) -> Size<Length> {
        self.element.as_widget().size_hint()
    }

    pub(crate) fn draw(
        &self,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        if let Some(tree) = self.tree {
            self.element
                .as_widget()
                .draw(tree, renderer, theme, style, layout, cursor, viewport);
        }
    }

    pub(crate) fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.tree.map_or(mouse::Interaction::None, |tree| {
            self.element
                .as_widget()
                .mouse_interaction(tree, layout, cursor, viewport, renderer)
        })
    }
}
