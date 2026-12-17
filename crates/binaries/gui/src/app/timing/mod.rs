//! Timed `update` and `view`, as the window runs them.
use crate::prelude::*;

use std::time::Instant;

use iced::{Element, Task};

use crate::perf::{Counters, probe};

use super::{App, Message};

impl App {
    pub(crate) fn timed_update(&mut self, message: Message) -> Task<Message> {
        // Absorbing a batch is not work worth sampling.
        if matches!(message, Message::Perf(_)) {
            return self.update(message);
        }
        let started = Instant::now();
        let task = self.update(message);
        self.perf.updated(started.elapsed());
        task
    }

    pub(crate) fn timed_view(&self) -> Element<'_, Message> {
        let before = Counters::now();
        let started = Instant::now();
        let root = self.view();
        let took = started.elapsed();
        let rows = Counters::now().since(before).rows_built;
        probe(root, took, rows, self.perf.budgets())
    }
}
