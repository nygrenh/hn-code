//! A chevron that rotates a quarter turn when `open` changes.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Duration;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::svg::{self, Renderer as _};
use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::{Color, Element, Event, Length, Radians, Rectangle, Size, mouse};

use crate::icons::{self, Icon};
use crate::settings::motion;

use super::{Tween, ease_out, redraw_requested};

const TURN: Duration = Duration::from_millis(200);

/// See the module docs.
#[derive(Debug)]
pub(crate) struct Chevron {
    size: f32,
    color: Color,
    open: bool,
    turn: Duration,
}

/// A right-pointing chevron that turns down when `open`.
pub(crate) fn chevron(size: f32, color: Color, open: bool, reduce: bool) -> Chevron {
    Chevron {
        size,
        color,
        open,
        turn: motion(TURN, reduce),
    }
}

impl Chevron {
    fn target(&self) -> f32 {
        if self.open { 1.0 } else { 0.0 }
    }
}

impl<M> Widget<M, iced::Theme, iced::Renderer> for Chevron {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Tween>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Tween::at(self.target()))
    }

    fn diff(&self, tree: &mut Tree) {
        tree.state
            .downcast_mut::<Tween>()
            .retarget(self.target(), self.turn, ease_out);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.size), Length::Fixed(self.size))
    }

    fn layout(&mut self, _: &mut Tree, _: &iced::Renderer, _: &layout::Limits) -> layout::Node {
        layout::Node::new(Size::new(self.size, self.size))
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _: &iced::Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let t = tree.state.downcast_ref::<Tween>().value(ease_out);
        let icon = svg::Svg::new(icons::handle(Icon::ChevronRight))
            .color(self.color)
            .rotation(Radians(t * std::f32::consts::FRAC_PI_2));
        renderer.draw_svg(icon, layout.bounds(), *viewport);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        _: Layout<'_>,
        _: mouse::Cursor,
        _: &iced::Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        _: &Rectangle,
    ) {
        if redraw_requested(event) && tree.state.downcast_ref::<Tween>().active() {
            shell.request_redraw();
        }
    }
}

impl<'a, M: 'a> From<Chevron> for Element<'a, M> {
    fn from(w: Chevron) -> Self {
        Element::new(w)
    }
}
