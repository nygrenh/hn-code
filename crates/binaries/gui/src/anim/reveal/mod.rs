//! Animates its content's height (or width) between 0 and natural size, clipping while it moves.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Duration;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget;
use iced::advanced::{Clipboard, Renderer as _, Shell, overlay};
use iced::{Element, Event, Length, Rectangle, Size, Vector, mouse};

use crate::settings::motion;
use crate::ui::host::{ChildRef, Custom, Inner, Kids, Refs, host};

use super::{Ease, Tween, redraw_requested, standard};

/// See the module docs.
pub(crate) struct Reveal<'a, M> {
    content: Element<'a, M>,
    slide: Slide,
}

struct Slide {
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
        slide: Slide {
            open,
            horizontal: false,
            grow_in: false,
            reduce,
            dur: Duration::from_millis(240),
            ease: standard,
        },
    }
}

impl<M> std::fmt::Debug for Reveal<'_, M> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Reveal")
            .field("open", &self.slide.open)
            .finish_non_exhaustive()
    }
}

impl<M> Reveal<'_, M> {
    /// Animates the width instead of the height.
    pub(crate) fn horizontal(mut self) -> Self {
        self.slide.horizontal = true;
        self.slide.dur = Duration::from_millis(280);
        self
    }
}

impl Slide {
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

impl<'a, M: 'a> From<Reveal<'a, M>> for Element<'a, M> {
    fn from(reveal: Reveal<'a, M>) -> Self {
        host(reveal.slide, vec![reveal.content])
    }
}

impl<M> Custom<M> for Slide {
    type State = Tween;

    fn state(&self) -> Tween {
        if self.grow_in {
            Tween::run(0.0, self.target(), self.dur_to(self.target()))
        } else {
            Tween::at(self.target())
        }
    }

    fn reconcile(&self, tween: &mut Tween) -> Inner {
        let target = self.target();
        tween.retarget(target, self.dur_to(target), self.ease);
        Inner::Keep
    }

    fn size(&self, children: Refs<'_, '_, M>) -> Size<Length> {
        let s = children
            .get(0)
            .map_or(Size::new(Length::Shrink, Length::Shrink), ChildRef::size);
        if self.horizontal {
            Size::new(Length::Shrink, s.height)
        } else {
            Size::new(s.width, Length::Shrink)
        }
    }

    fn layout(
        &mut self,
        tween: &mut Tween,
        mut children: Kids<'_, '_, M>,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let p = tween.value(self.ease);
        let Some(mut content) = children.get(0) else {
            return layout::Node::new(Size::ZERO);
        };
        let child = content.layout(renderer, limits);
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
        tween: &Tween,
        children: Refs<'_, '_, M>,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let p = tween.value(self.ease);
        let (Some(child), Some(content)) = (Self::child(layout), children.get(0)) else {
            return;
        };
        if p <= 0.001 {
            return;
        }
        if p >= 0.999 {
            content.draw(renderer, theme, style, child, cursor, viewport);
        } else if let Some(clip) = layout.bounds().intersection(viewport) {
            renderer.with_layer(clip, |r| {
                content.draw(r, theme, style, child, cursor, viewport);
            });
        }
    }

    fn operate(
        &mut self,
        _: &mut Tween,
        mut children: Kids<'_, '_, M>,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        if let (Some(child), Some(mut content)) = (Self::child(layout), children.get(0)) {
            content.operate(child, renderer, operation);
        }
    }

    fn update(
        &mut self,
        tween: &mut Tween,
        mut children: Kids<'_, '_, M>,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        if tween.active() {
            shell.invalidate_layout();
            if redraw_requested(event) {
                shell.request_redraw();
            }
        }
        if tween.value(self.ease) <= 0.001 {
            return;
        }
        let (Some(child), Some(mut content)) = (Self::child(layout), children.get(0)) else {
            return;
        };
        let cursor = if cursor.is_over(layout.bounds()) {
            cursor
        } else {
            mouse::Cursor::Unavailable
        };
        content.update(event, child, cursor, renderer, clipboard, shell, viewport);
    }

    fn mouse_interaction(
        &self,
        _: &Tween,
        children: Refs<'_, '_, M>,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let (Some(child), Some(content)) = (Self::child(layout), children.get(0)) else {
            return mouse::Interaction::None;
        };
        if !cursor.is_over(layout.bounds()) {
            return mouse::Interaction::None;
        }
        content.mouse_interaction(child, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        _: &'b mut Tween,
        children: Kids<'b, '_, M>,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, iced::Theme, iced::Renderer>> {
        let child = Self::child(layout)?;
        children
            .into_iter()
            .next()?
            .overlay(child, renderer, viewport, translation)
    }
}
