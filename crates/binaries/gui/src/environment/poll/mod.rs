//! Reading a running capture again: only while the page shows one and the master answers.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::{Duration, Instant};

use client_state::view::{MasterPhase, ProjectEnvironmentView};

use crate::app::App;

/// How often the page looks whether a read is due.
pub(crate) const TICK: Duration = Duration::from_secs(1);

/// Wait before a poll that failed is sent again.
const RETRY: Duration = Duration::from_secs(5);

/// When a running capture was first seen and is read next.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Watch {
    seen: Option<Instant>,
    due: Option<Instant>,
}

impl Watch {
    /// Plans the next read after an answer; none when nothing runs.
    pub(super) fn answered(&mut self, view: &ProjectEnvironmentView, now: Instant) {
        let seen = self.seen.unwrap_or(now);
        let next = view.next_read(now.saturating_duration_since(seen));
        self.seen = next.map(|_| seen);
        self.due = next.and_then(|wait| now.checked_add(wait));
    }

    /// A read was sent; its answer plans the next, and a failed one is tried again later.
    pub(super) fn asked(&mut self, now: Instant) {
        self.due = now.checked_add(RETRY);
    }

    pub(super) fn due(&self, now: Instant) -> bool {
        self.due.is_some_and(|due| now >= due)
    }
}

impl App {
    /// Whether an open page watches a capture on a connected master.
    pub(crate) fn environment_watching(&self) -> bool {
        self.layers.environment().is_some_and(|page| {
            page.watch.due.is_some() && self.environment_connected(page.project.master())
        })
    }

    pub(super) fn environment_connected(&self, master: client_state::re_exports::MasterId) -> bool {
        self.sink.is_some()
            && self
                .model
                .masters
                .iter()
                .any(|row| row.id == master && row.phase == MasterPhase::Ready)
    }
}
