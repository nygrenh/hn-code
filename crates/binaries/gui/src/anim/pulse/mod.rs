//! A status dot that optionally breathes.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::Radius;
use crate::ui::host::{Custom, Kids, Refs, host};

use std::time::{Duration, Instant};

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::{Clipboard, Renderer as _, Shell};
use iced::{Background, Border, Color, Element, Event, Length, Rectangle, Size, mouse, window};

/// Breathing period in seconds.
const PERIOD: f32 = 1.2;

/// See the module docs.
#[derive(Debug)]
pub(crate) struct Pulse {
    size: f32,
    color: Color,
    pulse: bool,
    phase: f32,
}

/// The time the dot started breathing.
#[derive(Debug)]
pub(crate) struct Epoch(Instant);

/// A still dot.
pub(crate) fn dot(size: f32, color: Color) -> Pulse {
    Pulse {
        size,
        color,
        pulse: false,
        phase: 0.0,
    }
}

impl Pulse {
    /// Breathes unless motion is reduced.
    pub(crate) fn pulse(mut self, yes: bool, reduce: bool) -> Self {
        self.pulse = yes && !reduce;
        self
    }
}

impl<'a, M: 'a> From<Pulse> for Element<'a, M> {
    fn from(pulse: Pulse) -> Self {
        host(pulse, Vec::new())
    }
}

impl<M> Custom<M> for Pulse {
    type State = Epoch;

    fn state(&self) -> Epoch {
        Epoch(Instant::now())
    }

    fn size(&self, _: Refs<'_, '_, M>) -> Size<Length> {
        Size::new(Length::Fixed(self.size), Length::Fixed(self.size))
    }

    fn layout(
        &mut self,
        _: &mut Epoch,
        _: Kids<'_, '_, M>,
        _: &iced::Renderer,
        _: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(Size::new(self.size, self.size))
    }

    fn draw(
        &self,
        Epoch(start): &Epoch,
        _: Refs<'_, '_, M>,
        renderer: &mut iced::Renderer,
        _: &iced::Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
        let k = if self.pulse {
            let t = start.elapsed().as_secs_f32() / PERIOD + self.phase;
            0.3 + 0.7 * (0.5 + 0.5 * (t * std::f32::consts::TAU).sin())
        } else {
            1.0
        };
        let border = Border {
            radius: Radius::Full.base().into(),
            ..Border::default()
        };
        renderer.fill_quad(
            Quad {
                bounds: layout.bounds(),
                border,
                ..Quad::default()
            },
            Background::Color(Color {
                a: self.color.a * k,
                ..self.color
            }),
        );
    }

    fn update(
        &mut self,
        _: &mut Epoch,
        _: Kids<'_, '_, M>,
        event: &Event,
        _: Layout<'_>,
        _: mouse::Cursor,
        _: &iced::Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        _: &Rectangle,
    ) {
        if let (true, Event::Window(window::Event::RedrawRequested(now))) = (self.pulse, event) {
            shell.request_redraw_at(*now + Duration::from_millis(33));
        }
    }
}
