//! The root widget: times layout, event dispatch, draw and redraw intervals of its child.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::{Clipboard, Shell};
use iced::{Element, Event, Rectangle, mouse, window};

use crate::app::Message;
use crate::ui::host::{Custom, Inner, Kids, Refs, host};

use super::{Budgets, Heartbeat, PerfMsg, Phase, SlowLog, Work, count};

/// At most one batch per interval, so measuring adds no rebuild per frame.
const BATCH_INTERVAL: Duration = Duration::from_secs(1);
/// Samples held between batches; the oldest are dropped.
const MAX_BATCH: usize = 2_048;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Sample {
    pub(crate) phase: Phase,
    pub(crate) took: Duration,
    /// When it was taken; a batch may arrive much later.
    pub(crate) at: Instant,
}

/// What the view that built this tree cost.
#[derive(Clone, Copy, Debug)]
struct Built {
    took: Duration,
    rows: u64,
}

#[derive(Debug, Default)]
struct Log {
    samples: VecDeque<Sample>,
    slow: SlowLog,
    /// The view not yet laid out.
    pending: Option<Built>,
    rows: u64,
    /// The last redraw, if a widget asked for the next frame.
    animating: Option<Instant>,
    sent: Option<Instant>,
    /// Program start, until the first frame is drawn.
    launched: Option<Instant>,
}

impl Log {
    fn record(&mut self, budgets: Budgets, phase: Phase, took: Duration) {
        let at = Instant::now();
        self.slow.observe(phase, took, budgets, self.rows, at);
        if self.samples.len() >= MAX_BATCH {
            self.samples.pop_front();
        }
        self.samples.push_back(Sample { phase, took, at });
    }

    /// The samples, once an interval has passed since the last batch.
    fn batch(&mut self, now: Instant) -> Option<Vec<Sample>> {
        let sent = *self.sent.get_or_insert(now);
        if now.saturating_duration_since(sent) < BATCH_INTERVAL || self.samples.is_empty() {
            return None;
        }
        self.sent = Some(now);
        Some(self.samples.drain(..).collect())
    }
}

struct Probe {
    built: Built,
    budgets: Budgets,
    beat: Heartbeat,
    launched: Option<Instant>,
}

/// Times `root`, which took `view` to build with `rows_built` transcript rows.
pub(crate) fn probe(
    root: Element<'_, Message>,
    view: Duration,
    rows_built: u64,
    budgets: Budgets,
    beat: Heartbeat,
    launched: Option<Instant>,
) -> Element<'_, Message> {
    let built = Built {
        took: view,
        rows: rows_built,
    };
    let probe = Probe {
        built,
        budgets,
        beat,
        launched,
    };
    host(probe, vec![root])
}

impl Custom<Message> for Probe {
    type State = RefCell<Log>;

    fn state(&self) -> Self::State {
        RefCell::new(Log {
            pending: Some(self.built),
            launched: self.launched,
            ..Log::default()
        })
    }

    fn reconcile(&self, state: &mut Self::State) -> Inner {
        state.get_mut().pending = Some(self.built);
        Inner::Keep
    }

    fn layout(
        &mut self,
        state: &mut Self::State,
        mut children: Kids<'_, '_, Message>,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let _beat = self.beat.enter(Work::Layout);
        let started = Instant::now();
        let node = children.get(0).map_or_else(
            || layout::Node::new(iced::Size::ZERO),
            |mut child| child.layout(renderer, limits),
        );
        let took = started.elapsed();
        let log = state.get_mut();
        let built = log.pending.take();
        if let Some(built) = built {
            log.rows = built.rows;
            log.record(self.budgets, Phase::View, built.took);
        }
        log.record(self.budgets, Phase::Layout, took);
        if let Some(built) = built {
            log.record(
                self.budgets,
                Phase::Rebuild,
                built.took.saturating_add(took),
            );
        }
        node
    }

    fn draw(
        &self,
        state: &Self::State,
        children: Refs<'_, '_, Message>,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let _beat = self.beat.enter(Work::Draw);
        let started = Instant::now();
        if let Some(child) = children.get(0) {
            child.draw(renderer, theme, style, layout, cursor, viewport);
        }
        let mut log = state.borrow_mut();
        log.record(self.budgets, Phase::Draw, started.elapsed());
        if let Some(launched) = log.launched.take() {
            tracing::info!(
                target: "hn_code_gui::perf",
                ms = launched.elapsed().as_millis(),
                "first frame drawn"
            );
        }
    }

    fn update(
        &mut self,
        state: &mut Self::State,
        mut children: Kids<'_, '_, Message>,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let _beat = self.beat.enter(Work::Event);
        let started = Instant::now();
        if let Some(mut child) = children.get(0) {
            child.update(event, layout, cursor, renderer, clipboard, shell, viewport);
        }
        let log = state.get_mut();
        log.record(self.budgets, Phase::Event, started.elapsed());
        let Event::Window(window::Event::RedrawRequested(now)) = event else {
            return;
        };
        count(|c| c.redraws += 1);
        if let Some(previous) = log.animating {
            let interval = now.saturating_duration_since(previous);
            log.record(self.budgets, Phase::Interval, interval);
        }
        log.animating =
            (shell.redraw_request() == window::RedrawRequest::NextFrame).then_some(*now);
        if let Some(samples) = log.batch(*now) {
            shell.publish(Message::Perf(PerfMsg::Frames(samples)));
        }
    }
}
