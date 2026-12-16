//! The animated prompt logo. It draws what the director shows and asks for a redraw only
//! at the next frame, blink or wake, so an idle logo costs nothing.
use crate::prelude::*;

use std::borrow::Cow;
use std::time::{Duration, Instant};

use client_logo::{Cells, CursorShape, Effect, Frame, Show, Stage, Tick};
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::text::Paragraph as _;
use iced::advanced::widget::{self, Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::{Element, Event, Length, Rectangle, Size, mouse, window};

use crate::app::Message;
use crate::theme::{Pal, Type};

use super::Ctx;

mod paint;

/// Half of one working blink.
const BLINK: Duration = Duration::from_millis(530);
/// The first "off" comes early, so a start of work reads at once.
const BLINK_LEAD: Duration = Duration::from_millis(265);
/// Redraw interval while an effect moves.
const MOTION_TICK: Duration = Duration::from_millis(16);
/// Line height as a share of the text size.
const LINE: f32 = 1.9;

/// The width of one monospace cell, as a share of the text size.
const CELL_SHARE: f32 = 0.6;

/// The cells that fit `width`, for choosing sequences before anything is measured.
pub(crate) fn cells_in(width: f32, text_size: f32) -> Cells {
    whole_cells(width, text_size * CELL_SHARE, Cells::SIDEBAR)
}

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

pub(crate) struct Logo {
    pal: Pal,
    text_size: f32,
    show: Show,
    epoch: Instant,
    cells: Option<Cells>,
    on_wake: Option<Message>,
}

#[derive(Debug, Default)]
struct State {
    /// Width of one cell, and the text size it was measured at.
    cell: f32,
    measured: f32,
    /// The wake already reported.
    woken: Option<Tick>,
}

/// What one instant shows.
struct Moment<'a> {
    frame: Cow<'a, Frame>,
    effect: Option<(Effect, f32)>,
    cursor_shown: bool,
    /// Until this changes; `None` while it stays.
    next: Option<Duration>,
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

    fn fitting(&self, width: f32, cell: f32) -> Cells {
        // Half a pixel of slack for rounding in layout.
        whole_cells(width + 0.5, cell, self.cells.unwrap_or(Cells::SIDEBAR))
    }

    fn moment(&self, cells: Cells, now: Instant) -> Moment<'_> {
        let now = Tick::new(now.saturating_duration_since(self.epoch));
        let (frame, effect, next, since) = match &self.show.stage {
            Stage::Resting {
                scene,
                motion,
                since,
            } => {
                let frame = client_logo::resting(scene, cells, *motion);
                (Cow::Owned(frame), None, None, *since)
            }
            Stage::Playing { timeline, started } => {
                let sample = timeline.sample(now.since(*started));
                let landed = started.after(timeline.duration());
                (
                    Cow::Borrowed(sample.frame),
                    sample.effect,
                    sample.next,
                    landed,
                )
            }
        };
        let blinking = frame
            .cursor
            .is_some_and(|c| c.shape == CursorShape::Blinking);
        let (cursor_shown, blink) = if blinking {
            let into = now.since(since).saturating_add(BLINK_LEAD);
            let halves = into.as_millis() / BLINK.as_millis();
            let left = into.as_millis() % BLINK.as_millis();
            let left = BLINK.saturating_sub(Duration::from_millis(
                u64::try_from(left).unwrap_or_default(),
            ));
            (halves.is_multiple_of(2), Some(left))
        } else {
            (true, None)
        };
        Moment {
            frame,
            effect,
            cursor_shown,
            next: [next, blink].into_iter().flatten().min(),
        }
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
            Some(cells) => (f32::from(cells.get()) * state.cell).min(limits.max().width),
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
