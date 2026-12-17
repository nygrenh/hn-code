//! A veil that fades out over what is under it, timed from when it started.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::{Duration, Instant};

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Renderer as _};
use iced::advanced::{Clipboard, Shell};
use iced::{Color, Element, Event, Length, Rectangle, Size, mouse, window};

use crate::theme::alpha;
use crate::ui::host::{Custom, Kids, Refs, host};

use super::{ease_out, redraw_requested};

struct Veil<M> {
    color: Color,
    started: Option<Instant>,
    len: Duration,
    on_shown: Option<M>,
}

/// `color` over the whole area, gone `len` after `started`.
///
/// `on_shown` is sent on each drawn frame, so the app can act once the content is laid out.
pub(crate) fn veil<'a, M: Clone + 'a>(
    color: Color,
    started: Option<Instant>,
    len: Duration,
    on_shown: Option<M>,
) -> Element<'a, M> {
    let veil = Veil {
        color,
        started,
        len,
        on_shown,
    };
    host(veil, Vec::new())
}

impl<M> Veil<M> {
    /// How much of the fade is left, `0..=1`.
    fn left(&self) -> f32 {
        let Some(started) = self.started else {
            return 0.0;
        };
        let t = started.elapsed().as_secs_f32() / self.len.as_secs_f32().max(1e-3);
        1.0 - ease_out(t.min(1.0))
    }
}

impl<M: Clone> Custom<M> for Veil<M> {
    type State = ();

    fn state(&self) {}

    fn size(&self, _: Refs<'_, '_, M>) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        (): &mut (),
        _: Kids<'_, '_, M>,
        _: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(limits.max())
    }

    fn draw(
        &self,
        (): &(),
        _: Refs<'_, '_, M>,
        renderer: &mut iced::Renderer,
        _: &iced::Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
        let left = self.left();
        if left > 0.0 {
            let quad = renderer::Quad {
                bounds: layout.bounds(),
                ..renderer::Quad::default()
            };
            renderer.fill_quad(quad, alpha(self.color, left));
        }
    }

    fn update(
        &mut self,
        (): &mut (),
        _: Kids<'_, '_, M>,
        event: &Event,
        _: Layout<'_>,
        _: mouse::Cursor,
        _: &iced::Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        _: &Rectangle,
    ) {
        if !redraw_requested(event) {
            return;
        }
        if let Some(message) = &self.on_shown {
            shell.publish(message.clone());
        }
        if self.left() > 0.0 {
            shell.request_redraw();
        }
    }
}
