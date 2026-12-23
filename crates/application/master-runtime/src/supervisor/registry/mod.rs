//! The supervisor task: the registry of actors and its event loop.
use crate::prelude::*;

use std::{
    collections::{HashMap, HashSet, VecDeque},
    num::NonZeroUsize,
    sync::Arc,
    time::Instant as StdInstant,
};

use id_base::SessionId;
use observe_base::tracing::{info, warn};
use runtime_base::{CancellationToken, TaskOwner};
use session_runtime::SessionHandle;
use tokio::{
    sync::mpsc,
    time::{Instant, MissedTickBehavior, interval, sleep_until},
};

use super::{
    Activated, ActivityLease, ActorContext, CloseMode, Command, Reply,
    task::{Event, actor_task},
};

use crate::OperationIndex;

mod commands;
mod events;

type Waiters = Vec<Reply<Activated>>;

/// One session's place in the registry.
enum Slot {
    Opening {
        generation: u64,
        token: CancellationToken,
        waiters: Waiters,
    },
    Running {
        generation: u64,
        token: CancellationToken,
        handle: SessionHandle,
        lease: ActivityLease,
        /// The last activation, or the last sweep that saw the actor busy or changed.
        last_used: Instant,
        /// The summary version the last sweep saw.
        seen_version: u64,
    },
    Closing {
        generation: u64,
        waiters: Waiters,
        closed: Vec<Reply<()>>,
        mode: CloseMode,
    },
    /// Being deleted: activation is refused.
    Retired,
    Backoff {
        until: Instant,
    },
    Unavailable,
}

/// The supervisor task's state. Built by [`Supervisor::new`](super::Supervisor::new).
pub(crate) struct Registry {
    context: Arc<ActorContext>,
    commands: mpsc::Receiver<Command>,
    events_tx: mpsc::UnboundedSender<Event>,
    events: mpsc::UnboundedReceiver<Event>,
    slots: HashMap<SessionId, Slot>,
    failures: HashMap<SessionId, VecDeque<Instant>>,
    /// Sessions this run marked unavailable in the index.
    marked: HashSet<SessionId>,
    generation: u64,
}

impl std::fmt::Debug for Registry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Registry")
            .field("slots", &self.slots.len())
            .finish_non_exhaustive()
    }
}

impl Registry {
    pub(super) fn new(context: Arc<ActorContext>, commands: mpsc::Receiver<Command>) -> Self {
        let (events_tx, events) = mpsc::unbounded_channel();
        Self {
            context,
            commands,
            events_tx,
            events,
            slots: HashMap::new(),
            failures: HashMap::new(),
            marked: HashSet::new(),
            generation: 0,
        }
    }

    /// Runs until `token` is cancelled, then shuts every actor down gracefully within
    /// `actor_shutdown_deadline`, aborting and joining the rest.
    ///
    /// # Errors
    ///
    /// `Internal` when an actor had to be aborted at the deadline. Earlier actor
    /// failures are logged and reflected in the index instead.
    pub(crate) async fn run(mut self, token: CancellationToken) -> Result<(), Error> {
        let parts = self.context.shared.config.parts();
        let capacity = NonZeroUsize::new(parts.max_open_sessions.saturating_mul(2))
            .unwrap_or(NonZeroUsize::MIN);
        let mut actors = TaskOwner::new("session-actors", capacity);
        let mut sweep = interval(parts.idle_sweep);
        sweep.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            let wake = self.next_backoff();
            tokio::select! {
                biased;
                () = token.cancelled() => break,
                Some(event) = self.events.recv() => self.on_event(event, &mut actors).await,
                Some(command) = self.commands.recv() => self.on_command(command, &mut actors).await,
                Some(joined) = actors.join_next(), if !actors.is_empty() => {
                    if let Err(error) = joined {
                        warn!(error = %error, "session actor task ended abnormally");
                    }
                }
                () = sleep_until(wake.unwrap_or_else(Instant::now)), if wake.is_some() => {
                    self.restart_due(&mut actors);
                }
                _ = sweep.tick() => { self.sweep_idle(); self.operations().sweep(|session| self.slots.contains_key(session)); },
            }
        }
        self.shutdown(actors).await
    }

    /// Spawns an actor task for `session_id`; returns its generation and token.
    fn spawn(
        &mut self,
        session_id: SessionId,
        actors: &mut TaskOwner,
    ) -> Result<(u64, CancellationToken), Error> {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let token = actors.token().child();
        let context = Arc::clone(&self.context);
        let events = self.events_tx.clone();
        let actor_token = token.clone();
        let operations = self.operations().open(session_id);
        actors
            .spawn("session-actor", move |_owner_token| {
                actor_task(
                    context,
                    session_id,
                    generation,
                    actor_token,
                    events,
                    operations,
                )
            })
            .map_err(|source| Error::runtime(source, "session actor not started"))?;
        Ok((generation, token))
    }

    fn operations(&self) -> &OperationIndex {
        &self.context.shared.ports.operations
    }

    fn open_actors(&self) -> usize {
        self.slots
            .values()
            .filter(|slot| {
                matches!(
                    slot,
                    Slot::Opening { .. } | Slot::Running { .. } | Slot::Closing { .. }
                )
            })
            .count()
    }

    fn next_backoff(&self) -> Option<Instant> {
        self.slots
            .values()
            .filter_map(|slot| match slot {
                Slot::Backoff { until } => Some(*until),
                _ => None,
            })
            .min()
    }

    async fn shutdown(&mut self, mut actors: TaskOwner) -> Result<(), Error> {
        for slot in self.slots.values_mut() {
            if let Slot::Opening { waiters, .. } | Slot::Closing { waiters, .. } = slot {
                for waiter in waiters.drain(..) {
                    let _gone = waiter.send(Err(Error::shutting_down()));
                }
            }
            // Dropped close waiters read the shutdown as `ShuttingDown`.
            if let Slot::Closing { closed, .. } = slot {
                closed.clear();
            }
        }
        let deadline =
            StdInstant::now() + self.context.shared.config.parts().actor_shutdown_deadline;
        let report = actors.shutdown(deadline).await;
        info!(
            completed = report.completed(),
            aborted = report.aborted().len(),
            failed = report.failures().len(),
            "session actors stopped"
        );
        report
            .into_result()
            .map_err(|source| Error::runtime(source, "session actors did not stop cleanly"))?;
        while self.operations().any_active() {
            if StdInstant::now() >= deadline {
                return Err(master_runtime_err!(
                    Busy,
                    "physical operations did not drain"
                ));
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        Ok(())
    }
}
