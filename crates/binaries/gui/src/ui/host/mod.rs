//! The GUI's one `iced::advanced::Widget`. It owns tag, state, children and diff;
//! custom widgets implement [`Custom`] and never see a widget tree.
#![expect(
    clippy::disallowed_types,
    reason = "the one place that implements the iced widget contract"
)]
use crate::prelude::*;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{self, Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget, overlay};
use iced::{Element, Event, Length, Rectangle, Size, Vector, mouse};

pub(crate) use kids::{Child, ChildRef, Kids, Refs};

mod kids;

/// What a rebuilt widget does with its children's state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Inner {
    Keep,
    /// The widget now shows something else: drop focus, presses and the like.
    Reset,
}

/// A custom widget. The defaults make a transparent wrapper around the first child.
#[expect(
    clippy::too_many_arguments,
    reason = "mirrors the iced Widget signatures"
)]
pub(crate) trait Custom<M> {
    type State: 'static;

    fn state(&self) -> Self::State;

    /// Brings state kept from the previous view up to date.
    fn reconcile(&self, _state: &mut Self::State) -> Inner {
        Inner::Keep
    }

    /// Whether child `index` keeps its state undiffed; its element is then a stand-in
    /// that must not be laid out, drawn or sent events.
    fn parked(&self, _index: usize) -> bool {
        false
    }

    fn size(&self, children: Refs<'_, '_, M>) -> Size<Length> {
        children
            .get(0)
            .map_or(Size::new(Length::Shrink, Length::Shrink), ChildRef::size)
    }

    fn size_hint(&self, children: Refs<'_, '_, M>) -> Size<Length> {
        self.size(children)
    }

    fn layout(
        &mut self,
        _state: &mut Self::State,
        mut children: Kids<'_, '_, M>,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        children.get(0).map_or_else(
            || layout::Node::new(Size::ZERO),
            |mut child| child.layout(renderer, limits),
        )
    }

    fn draw(
        &self,
        _state: &Self::State,
        children: Refs<'_, '_, M>,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        if let Some(child) = children.get(0) {
            child.draw(renderer, theme, style, layout, cursor, viewport);
        }
    }

    fn operate(
        &mut self,
        _state: &mut Self::State,
        mut children: Kids<'_, '_, M>,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        if let Some(mut child) = children.get(0) {
            child.operate(layout, renderer, operation);
        }
    }

    fn update(
        &mut self,
        _state: &mut Self::State,
        mut children: Kids<'_, '_, M>,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        if let Some(mut child) = children.get(0) {
            child.update(event, layout, cursor, renderer, clipboard, shell, viewport);
        }
    }

    fn mouse_interaction(
        &self,
        _state: &Self::State,
        children: Refs<'_, '_, M>,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        children.get(0).map_or(mouse::Interaction::None, |child| {
            child.mouse_interaction(layout, cursor, viewport, renderer)
        })
    }

    fn overlay<'b>(
        &'b mut self,
        _state: &'b mut Self::State,
        children: Kids<'b, '_, M>,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, iced::Theme, iced::Renderer>> {
        children
            .into_iter()
            .next()?
            .overlay(layout, renderer, viewport, translation)
    }
}

/// `widget` over `children`, as an element.
pub(crate) fn host<'a, M: 'a>(
    widget: impl Custom<M> + 'a,
    children: Vec<Element<'a, M>>,
) -> Element<'a, M> {
    Element::new(Host { widget, children })
}

struct Host<'a, W, M> {
    widget: W,
    children: Vec<Element<'a, M>>,
}

/// Wraps every state, so an equal tag always means an equal state type.
struct Held<S>(S);

impl<M, W: Custom<M>> Widget<M, iced::Theme, iced::Renderer> for Host<'_, W, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Held<W::State>>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Held(self.widget.state()))
    }

    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        // Some iced containers call this without comparing tags first.
        if tree.tag != self.tag() {
            *tree = Tree {
                tag: self.tag(),
                state: self.state(),
                children: self.children(),
            };
            return;
        }
        match self
            .widget
            .reconcile(&mut tree.state.downcast_mut::<Held<W::State>>().0)
        {
            Inner::Keep => {
                if (0..self.children.len()).any(|index| self.widget.parked(index)) {
                    let children: Vec<_> = self.children.iter().enumerate().collect();
                    tree.diff_children_custom(
                        &children,
                        |tree, (index, child)| {
                            if !self.widget.parked(*index) {
                                tree.diff(child.as_widget());
                            }
                        },
                        |(_, child)| Tree::new(child.as_widget()),
                    );
                } else {
                    tree.diff_children(&self.children);
                }
            }
            Inner::Reset => tree.children = self.children(),
        }
    }

    fn size(&self) -> Size<Length> {
        self.widget.size(Refs::new(&self.children, &[]))
    }

    fn size_hint(&self) -> Size<Length> {
        self.widget.size_hint(Refs::new(&self.children, &[]))
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.widget.layout(
            &mut tree.state.downcast_mut::<Held<W::State>>().0,
            Kids::new(&mut self.children, &mut tree.children),
            renderer,
            limits,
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
        self.widget.draw(
            &tree.state.downcast_ref::<Held<W::State>>().0,
            Refs::new(&self.children, &tree.children),
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        self.widget.operate(
            &mut tree.state.downcast_mut::<Held<W::State>>().0,
            Kids::new(&mut self.children, &mut tree.children),
            layout,
            renderer,
            operation,
        );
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
        self.widget.update(
            &mut tree.state.downcast_mut::<Held<W::State>>().0,
            Kids::new(&mut self.children, &mut tree.children),
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.widget.mouse_interaction(
            &tree.state.downcast_ref::<Held<W::State>>().0,
            Refs::new(&self.children, &tree.children),
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, iced::Theme, iced::Renderer>> {
        self.widget.overlay(
            &mut tree.state.downcast_mut::<Held<W::State>>().0,
            Kids::new(&mut self.children, &mut tree.children),
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

#[cfg(test)]
mod tests;
