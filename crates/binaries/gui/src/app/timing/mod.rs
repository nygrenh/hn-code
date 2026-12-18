//! Timed `update` and `view`, as the window runs them.
use crate::prelude::*;

use std::time::Instant;

use iced::{Element, Task};

use crate::perf::{Counters, PerfMsg, Work, probe};

use super::feedback::AppTrouble;
use super::{App, Event, Message};

impl App {
    /// Takes in timing as of `now`; effects follow how slow the window has been.
    pub(crate) fn absorb_perf(&mut self, message: PerfMsg, now: Instant) -> Task<Message> {
        if let Some(stall) = self.perf.absorb(message, now) {
            self.report(Event::App(AppTrouble::Stalled(stall)));
        }
        if self.appearance.slowed() == self.perf.reduced() {
            return Task::none();
        }
        self.appearance.set_slowed(self.perf.reduced());
        self.logo_sync()
    }

    pub(crate) fn timed_update(&mut self, message: Message) -> Task<Message> {
        // Absorbing a batch is not work worth sampling.
        if matches!(message, Message::Perf(_)) {
            return self.update(message);
        }
        let _beat = self.perf.beat().enter(Work::Update);
        let started = Instant::now();
        let task = self.update(message);
        self.perf.updated(started.elapsed());
        task
    }

    pub(crate) fn timed_view(&self) -> Element<'_, Message> {
        let _beat = self.perf.beat().enter(Work::View);
        let before = Counters::now();
        let started = Instant::now();
        let root = self.view();
        let took = started.elapsed();
        let rows = Counters::now().since(before).rows_built;
        probe(
            root,
            took,
            rows,
            self.perf.budgets(),
            self.perf.beat().clone(),
            self.perf.launched(),
        )
    }
}
