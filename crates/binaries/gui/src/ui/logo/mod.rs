//! The animated prompt logo. It draws what the director shows and asks for a redraw only
//! at the next frame, blink or wake, so an idle logo costs nothing.
use crate::prelude::*;

use std::time::{Duration, Instant};

use client_logo::{Cells, Show, Tick};
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::text::Paragraph as _;
use iced::advanced::widget::{self, Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::{Element, Event, Length, Rectangle, Size, mouse, window};

use crate::app::Message;
use crate::theme::{Pal, Type};

use super::Ctx;

use moment::Moment;

mod moment;
mod paint;

/// Redraw interval while an effect moves.
const MOTION_TICK: Duration = Duration::from_millis(16);
/// Line height as a share of the text size.
const LINE: f32 = 1.9;

/// Whole cells in `width`, at most `most`.
fn whole_cells(width: f32, cell: f32, most: Cells) -> Cells {
    let mut cells = 0;
    let mut used = cell;
    while cell > 0.0 && used <= width && cells < most.get() {
        cells += 1;
        used += cell;
    }
    Cells::new(cells)
}

#[derive(Clone, Copy)]
struct Measure {
    known: Option<Cells>,
    message: fn(Cells) -> Message,
}

pub(crate) struct Logo {
    pal: Pal,
    text_size: f32,
    show: Show,
    epoch: Instant,
    cells: Option<Cells>,
    on_wake: Option<Message>,
    /// The width the host has, and how to tell it another.
    on_measure: Option<Measure>,
}

#[derive(Debug, Default)]
struct State {
    /// Width of one cell, and the text size it was measured at.
    cell: f32,
    measured: f32,
    /// The wake already reported.
    woken: Option<Tick>,
}

impl Logo {
    pub(crate) fn new(ctx: Ctx, show: Show, epoch: Instant) -> Self {
        Self {
            pal: ctx.pal,
            text_size: ctx.text_size(Type::Body),
            show,
            epoch,
            cells: None,
            on_wake: None,
            on_measure: None,
        }
    }

    /// Pins the width to `cells` instead of filling.
    pub(crate) const fn cells(mut self, cells: Cells) -> Self {
        self.cells = Some(cells);
        self
    }

    /// Display size, for review.
    pub(crate) fn large(mut self, ctx: Ctx) -> Self {
        self.text_size = ctx.text_size(Type::Display);
        self
    }

    /// Published when the director has something due.
    pub(crate) fn on_wake(mut self, message: Message) -> Self {
        self.on_wake = Some(message);
        self
    }

    /// Published when the cells that fit differ from `known`.
    pub(crate) fn on_measure(
        mut self,
        known: Option<Cells>,
        message: fn(Cells) -> Message,
    ) -> Self {
        self.on_measure = Some(Measure { known, message });
        self
    }

    fn fitting(&self, width: f32, cell: f32) -> Cells {
        // A cursor past the text needs its gap; half a pixel absorbs layout rounding.
        let room = width - self.text_size * paint::CURSOR_GAP + 0.5;
        whole_cells(room, cell, self.cells.unwrap_or(Cells::SIDEBAR))
    }
}

impl Logo {
    fn moment(&self, cells: Cells, now: Instant) -> Moment<'_> {
        let now = Tick::new(now.saturating_duration_since(self.epoch));
        Moment::at(&self.show, cells, now)
    }
}

impl Widget<Message, iced::Theme, iced::Renderer> for Logo {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        let width = if self.cells.is_some() {
            Length::Shrink
        } else {
            Length::Fill
        };
        Size::new(width, Length::Fixed(self.text_size * LINE))
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        _: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<State>();
        if state.measured.to_bits() != self.text_size.to_bits() {
            const SAMPLE: &str = "0000000000";
            let paragraph = paint::Paragraph::with_text(paint::text(SAMPLE, self.text_size));
            state.cell = paragraph.min_width() / 10.0;
            state.measured = self.text_size;
        }
        let width = match self.cells {
            Some(cells) => {
                let gap = self.text_size * paint::CURSOR_GAP;
                (f32::from(cells.get()) * state.cell + gap).min(limits.max().width)
            }
            None => limits.max().width,
        };
        layout::Node::new(Size::new(width, self.text_size * LINE))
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
        let cell = tree.state.downcast_ref::<State>().cell;
        let bounds = layout.bounds();
        let Some(visible) = bounds.intersection(viewport) else {
            return;
        };
        let moment = self.moment(self.fitting(bounds.width, cell), Instant::now());
        paint::Painter {
            pal: self.pal,
            bounds,
            visible,
            cell,
            text_size: self.text_size,
        }
        .paint(renderer, &moment.frame, moment.effect, moment.cursor_shown);
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        _: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        let cell = tree.state.downcast_ref::<State>().cell;
        let cells = self.fitting(layout.bounds().width, cell);
        let text = self.moment(cells, Instant::now()).frame.plain();
        operation.text(None, layout.bounds(), &text);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &iced::Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let Event::Window(window::Event::RedrawRequested(now)) = event else {
            return;
        };
        let state = tree.state.downcast_mut::<State>();
        if let (Some(wake), Some(message)) = (self.show.wake, &self.on_wake) {
            let due = self.epoch + wake.since_epoch();
            if *now < due {
                shell.request_redraw_at(due);
            } else if state.woken != Some(wake) {
                state.woken = Some(wake);
                shell.publish(message.clone());
            }
        }
        if let Some(Measure { known, message }) = self.on_measure {
            let cells = self.fitting(layout.bounds().width, state.cell);
            if known != Some(cells) {
                shell.publish(message(cells));
            }
        }
        // Off screen there is nothing to animate.
        if layout.bounds().intersection(viewport).is_none() {
            return;
        }
        let moment = self.moment(self.fitting(layout.bounds().width, state.cell), *now);
        if moment.effect.is_some() {
            shell.request_redraw_at(*now + MOTION_TICK);
        } else if let Some(next) = moment.next {
            shell.request_redraw_at(*now + next);
        }
    }
}

impl<'a> From<Logo> for Element<'a, Message> {
    fn from(logo: Logo) -> Self {
        Element::new(logo)
    }
}
