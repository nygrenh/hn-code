//! A thread that notices a stalled UI thread while it is still stalled.
use crate::prelude::*;

use std::io;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::{Beat, Budgets, Heartbeat, Work};

const POLL: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Stall {
    pub(crate) work: Work,
    pub(crate) lasted: Duration,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Finding {
    /// Over the warning budget and still running.
    Ongoing(Stall),
    /// Ended after at least the report budget.
    Over(Stall),
}

/// Turns heartbeat readings into findings.
#[derive(Debug)]
pub(crate) struct Detector {
    budgets: Budgets,
    stalled: Option<Beat>,
}

impl Detector {
    pub(crate) const fn new(budgets: Budgets) -> Self {
        Self {
            budgets,
            stalled: None,
        }
    }

    /// `now` is on the heartbeat's clock.
    pub(crate) fn observe(&mut self, beat: Option<Beat>, now: Duration) -> Option<Finding> {
        let stall = |of: Beat| Stall {
            work: of.work,
            lasted: now.saturating_sub(of.since),
        };
        if let Some(stalled) = self.stalled {
            if beat == Some(stalled) {
                return None;
            }
            self.stalled = None;
            let over = stall(stalled);
            return (over.lasted >= self.budgets.stall_report()).then_some(Finding::Over(over));
        }
        let running = beat?;
        let ongoing = stall(running);
        if ongoing.lasted < self.budgets.stall_warn() {
            return None;
        }
        self.stalled = Some(running);
        Some(Finding::Ongoing(ongoing))
    }
}

pub(crate) type Body = Box<dyn FnOnce() + Send>;

/// How the thread is started; tests substitute a failing one.
pub(crate) type Spawn = fn(Body) -> io::Result<JoinHandle<()>>;

pub(crate) fn spawn(body: Body) -> io::Result<JoinHandle<()>> {
    thread::Builder::new()
        .name("ui-watchdog".into())
        .spawn(body)
}

/// The running thread; dropping it also stops the thread, without waiting.
#[derive(Debug)]
pub(crate) struct Watchdog {
    stop: Sender<()>,
    /// Disconnects when the thread's body returns.
    done: Receiver<()>,
    join: JoinHandle<()>,
}

impl Watchdog {
    /// `report` gets each stall that ended after the report budget; it must not block.
    ///
    /// # Errors
    /// [`ErrorKind::Runtime`] when the thread cannot be spawned.
    pub(crate) fn start(
        spawn: Spawn,
        beat: Heartbeat,
        budgets: Budgets,
        report: impl Fn(Stall) + Send + 'static,
    ) -> Result<Self, Error> {
        let (stop, stopped) = mpsc::channel();
        let (finished, done) = mpsc::channel();
        let join = spawn(Box::new(move || {
            let _finished = finished;
            watch(&stopped, &beat, budgets, report);
        }))
        .map_err(|source| gui_err!(Runtime, "watchdog thread could not be started", source))?;
        Ok(Self { stop, done, join })
    }

    /// Stops the thread and joins it, waiting at most `within`.
    ///
    /// # Errors
    /// [`ErrorKind::Runtime`] when the thread panicked or did not stop in time; it is then left
    /// detached.
    pub(crate) fn shutdown(self, within: Duration) -> Result<(), Error> {
        if self.stop.send(()).is_err() {
            tracing::debug!(target: "hn_code_gui::perf", "watchdog thread had already ended");
        }
        if self.done.recv_timeout(within) == Err(RecvTimeoutError::Timeout) {
            return Err(gui_err!(Runtime, "watchdog thread did not stop in time"));
        }
        self.join
            .join()
            .map_err(|_panic| gui_err!(Runtime, "watchdog thread panicked"))
    }
}

fn watch(stopped: &Receiver<()>, beat: &Heartbeat, budgets: Budgets, report: impl Fn(Stall)) {
    let mut detector = Detector::new(budgets);
    while stopped.recv_timeout(POLL) == Err(RecvTimeoutError::Timeout) {
        match detector.observe(beat.read(), beat.now()) {
            Some(Finding::Ongoing(stall)) => tracing::warn!(
                target: "hn_code_gui::perf",
                work = ?stall.work,
                ms = stall.lasted.as_millis(),
                "ui thread is stalled"
            ),
            Some(Finding::Over(stall)) => {
                tracing::warn!(
                    target: "hn_code_gui::perf",
                    work = ?stall.work,
                    ms = stall.lasted.as_millis(),
                    "ui thread stall ended"
                );
                report(stall);
            }
            None => {}
        }
    }
}
