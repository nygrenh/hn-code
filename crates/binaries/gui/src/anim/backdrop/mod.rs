//! A background that fades between a resting and a hovered colour behind its content.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::{Duration, Instant};

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::{self, Tree, tree};
use iced::advanced::{Clipboard, Renderer as _, Shell, Widget, overlay};
use iced::{Background, Border, Color, Element, Event, Length, Rectangle, Size, Vector, mouse};

use crate::settings::motion;

use super::{ease_out, mix, redraw_requested};

const FADE: Duration = Duration::from_millis(140);

#[derive(Debug)]
struct BackdropState {
    from: Color,
    to: Color,
    start: Option<Instant>,
    hovered: bool,
    len: Duration,
}

impl BackdropState {
    fn current(&self) -> Color {
        match self.start {
            None => self.to,
            Some(s) => {
                let t = (s.elapsed().as_secs_f32() / self.len.as_secs_f32().max(1e-3)).min(1.0);
                mix(self.from, self.to, ease_out(t))
            }
        }
    }

    fn active(&self) -> bool {
        self.start.is_some_and(|s| s.elapsed() < self.len)
    }
}

/// See the module docs.
pub(crate) struct Backdrop<'a, M> {
    content: Element<'a, M>,
    base: Color,
    hover: Color,
    radius: f32,
    len: Duration,
}

/// Fades `hover` in behind `content` while the pointer is over it.
pub(crate) fn backdrop<'a, M>(
    content: impl Into<Element<'a, M>>,
    base: Color,
    hover: Color,
    radius: f32,
    reduce: bool,
) -> Backdrop<'a, M> {
    Backdrop {
        content: content.into(),
        base,
        hover,
        radius,
        len: motion(FADE, reduce),
    }
}

impl<M> std::fmt::Debug for Backdrop<'_, M> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Backdrop")
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

impl<M> Backdrop<'_, M> {
    fn sync(&self, st: &mut BackdropState) {
        st.len = self.len;
        let want = if st.hovered { self.hover } else { self.base };
        if want != st.to {
            st.from = st.current();
            st.to = want;
            st.start = Some(Instant::now());
        }
    }
}

impl<M> Widget<M, iced::Theme, iced::Renderer> for Backdrop<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<BackdropState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(BackdropState {
            from: self.base,
            to: self.base,
            start: None,
            hovered: false,
            len: self.len,
        })
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
        self.sync(tree.state.downcast_mut());
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        match tree.children.first_mut() {
            Some(state) => self.content.as_widget_mut().layout(state, renderer, limits),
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
        let color = tree.state.downcast_ref::<BackdropState>().current();
        if color.a > 0.002 {
            let border = Border {
                radius: self.radius.into(),
                ..Border::default()
            };
            renderer.fill_quad(
                Quad {
                    bounds: layout.bounds(),
                    border,
                    ..Quad::default()
                },
                Background::Color(color),
            );
        }
        if let Some(state) = tree.children.first() {
            self.content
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
            self.content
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
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        if let Some(state) = tree.children.first_mut() {
            self.content.as_widget_mut().update(
                state, event, layout, cursor, renderer, clipboard, shell, viewport,
            );
        }
        let hovered = cursor.is_over(layout.bounds());
        let st = tree.state.downcast_mut::<BackdropState>();
        if hovered != st.hovered {
            st.hovered = hovered;
            self.sync(st);
            shell.request_redraw();
        }
        if st.active() && redraw_requested(event) {
            shell.request_redraw();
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
                self.content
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
    ) -> Option<overlay::Element<'b, M, iced::Theme, iced::Renderer>> {
        let state = tree.children.first_mut()?;
        self.content
            .as_widget_mut()
            .overlay(state, layout, renderer, viewport, translation)
    }
}

impl<'a, M: 'a> From<Backdrop<'a, M>> for Element<'a, M> {
    fn from(w: Backdrop<'a, M>) -> Self {
        Element::new(w)
    }
}
