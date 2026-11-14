//! Animates its content's height (or width) between 0 and natural size, clipping while it moves.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Duration;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{self, Tree, tree};
use iced::advanced::{Clipboard, Renderer as _, Shell, Widget, overlay};
use iced::{Element, Event, Length, Rectangle, Size, Vector, mouse};

use crate::settings::motion;

use super::{Ease, Tween, redraw_requested, standard};

/// See the module docs.
pub(crate) struct Reveal<'a, M> {
    content: Element<'a, M>,
    open: bool,
    horizontal: bool,
    grow_in: bool,
    reduce: bool,
    dur: Duration,
    ease: Ease,
}

/// Shows `content` when `open`, sliding it in and out unless `reduce` motion is set.
pub(crate) fn reveal<'a, M>(
    content: impl Into<Element<'a, M>>,
    open: bool,
    reduce: bool,
) -> Reveal<'a, M> {
    Reveal {
        content: content.into(),
        open,
        horizontal: false,
        grow_in: false,
        reduce,
        dur: Duration::from_millis(240),
        ease: standard,
    }
}

impl<M> std::fmt::Debug for Reveal<'_, M> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Reveal")
            .field("open", &self.open)
            .finish_non_exhaustive()
    }
}

impl<M> Reveal<'_, M> {
    /// Animates the width instead of the height.
    pub(crate) fn horizontal(mut self) -> Self {
        self.horizontal = true;
        self.dur = Duration::from_millis(280);
        self
    }

    fn target(&self) -> f32 {
        if self.open { 1.0 } else { 0.0 }
    }

    /// Closing is quicker than opening: leaving content should get out of the way.
    fn dur_to(&self, target: f32) -> Duration {
        motion(
            if target < 0.5 {
                self.dur.mul_f32(0.75)
            } else {
                self.dur
            },
            self.reduce,
        )
    }

    fn child<'l>(layout: Layout<'l>) -> Option<Layout<'l>> {
        layout.children().next()
    }
}

impl<M> Widget<M, iced::Theme, iced::Renderer> for Reveal<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Tween>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(if self.grow_in {
            Tween::run(0.0, self.target(), self.dur_to(self.target()))
        } else {
            Tween::at(self.target())
        })
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
        let target = self.target();
        tree.state
            .downcast_mut::<Tween>()
            .retarget(target, self.dur_to(target), self.ease);
    }

    fn size(&self) -> Size<Length> {
        let s = self.content.as_widget().size();
        if self.horizontal {
            Size::new(Length::Shrink, s.height)
        } else {
            Size::new(s.width, Length::Shrink)
        }
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let p = tree.state.downcast_ref::<Tween>().value(self.ease);
        let Some(state) = tree.children.first_mut() else {
            return layout::Node::new(Size::ZERO);
        };
        let child = self.content.as_widget_mut().layout(state, renderer, limits);
        let s = child.size();
        let size = if self.horizontal {
            Size::new(s.width * p, s.height)
        } else {
            Size::new(s.width, s.height * p)
        };
        layout::Node::with_children(size, vec![child])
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
        let p = tree.state.downcast_ref::<Tween>().value(self.ease);
        let (Some(child), Some(state)) = (Self::child(layout), tree.children.first()) else {
            return;
        };
        if p <= 0.001 {
            return;
        }
        let content = self.content.as_widget();
        if p >= 0.999 {
            content.draw(state, renderer, theme, style, child, cursor, viewport);
        } else if let Some(clip) = layout.bounds().intersection(viewport) {
            renderer.with_layer(clip, |r| {
                content.draw(state, r, theme, style, child, cursor, viewport);
            });
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        if let (Some(child), Some(state)) = (Self::child(layout), tree.children.first_mut()) {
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
        let tween = *tree.state.downcast_ref::<Tween>();
        if tween.active() {
            shell.invalidate_layout();
            if redraw_requested(event) {
                shell.request_redraw();
            }
        }
        if tween.value(self.ease) <= 0.001 {
            return;
        }
        let Some(child) = Self::child(layout) else {
            return;
        };
        let Some(state) = tree.children.first_mut() else {
            return;
        };
        let cursor = if cursor.is_over(layout.bounds()) {
            cursor
        } else {
            mouse::Cursor::Unavailable
        };
        self.content.as_widget_mut().update(
            state, event, child, cursor, renderer, clipboard, shell, viewport,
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
        let (Some(child), Some(state)) = (Self::child(layout), tree.children.first()) else {
            return mouse::Interaction::None;
        };
        if !cursor.is_over(layout.bounds()) {
            return mouse::Interaction::None;
        }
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
        let child = Self::child(layout)?;
        let state = tree.children.first_mut()?;
        self.content
            .as_widget_mut()
            .overlay(state, child, renderer, viewport, translation)
    }
}

impl<'a, M: 'a> From<Reveal<'a, M>> for Element<'a, M> {
    fn from(w: Reveal<'a, M>) -> Self {
        Element::new(w)
    }
}
