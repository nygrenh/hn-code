//! Actor task events: open, exit, failure accounting and restart with backoff.
use crate::prelude::*;

use catalog::{AvailabilityReason, SessionAvailability};
use id_base::SessionId;
use observe_base::tracing::{info, warn};
use runtime_base::TaskOwner;
use tokio::time::Instant;

use super::{Registry, Slot, Waiters};
use crate::supervisor::{
    Activated, ActivityLease, CloseMode,
    task::{Event, Exit},
};

impl Registry {
    pub(super) async fn on_event(&mut self, event: Event, actors: &mut TaskOwner) {
        match event {
            Event::Opened {
                session_id,
                generation,
                handle,
            } => {
                let Some(Slot::Opening {
                    generation: current,
                    ..
                }) = self.slots.get(&session_id)
                else {
                    return;
                };
                if *current != generation {
                    return;
                }
                let Some(Slot::Opening { token, waiters, .. }) = self.slots.remove(&session_id)
                else {
                    return;
                };
                let lease = ActivityLease::new();
                for waiter in waiters {
                    let _gone = waiter.send(Ok(Activated {
                        handle: handle.clone(),
                        lease: lease.clone(),
                    }));
                }
                let seen_version = handle.status().current().summary_version;
                self.slots.insert(
                    session_id,
                    Slot::Running {
                        seen_version,
                        generation,
                        token,
                        handle,
                        lease,
                        last_used: Instant::now(),
                    },
                );
                if self.marked.remove(&session_id) {
                    self.mark(session_id, SessionAvailability::Ok).await;
                }
            }
            Event::Exited {
                session_id,
                generation,
                exit,
            } => self.on_exit(session_id, generation, exit, actors).await,
        }
    }

    async fn on_exit(
        &mut self,
        session_id: SessionId,
        generation: u64,
        exit: Exit,
        actors: &mut TaskOwner,
    ) {
        let current = match self.slots.get(&session_id) {
            Some(
                Slot::Opening { generation, .. }
                | Slot::Running { generation, .. }
                | Slot::Closing { generation, .. },
            ) => *generation,
            _ => return,
        };
        if current != generation {
            return;
        }
        let (waiters, closed, mode) = match self.slots.remove(&session_id) {
            Some(Slot::Opening { waiters, .. }) => (waiters, Vec::new(), None),
            Some(Slot::Closing {
                waiters,
                closed,
                mode,
                ..
            }) => (waiters, closed, Some(mode)),
            _ => (Vec::new(), Vec::new(), None),
        };
        if mode == Some(CloseMode::Retire) && self.operations().is_active(session_id) {
            for waiter in closed {
                let _gone = waiter.send(Err(master_runtime_err!(
                    Busy,
                    "session has unresolved physical work"
                )));
            }
            self.on_exit_kind(session_id, exit, waiters, actors).await;
            return;
        }
        if mode == Some(CloseMode::Retire) {
            self.slots.insert(session_id, Slot::Retired);
            for waiter in waiters {
                let _gone = waiter.send(Err(Error::session_gone()));
            }
            notify(closed);
            return;
        }
        self.on_exit_kind(session_id, exit, waiters, actors).await;
        notify(closed);
    }

    async fn on_exit_kind(
        &mut self,
        session_id: SessionId,
        exit: Exit,
        waiters: Waiters,
        actors: &mut TaskOwner,
    ) {
        match exit {
            Exit::Closed => {
                if !waiters.is_empty() {
                    self.respawn(session_id, waiters, actors);
                }
            }
            Exit::OpenFailed(error) if error.is_permanent_open_failure() => {
                warn!(session = %session_id, error = %error, "session database unusable");
                self.give_up(session_id, waiters, "session database failed validation")
                    .await;
            }
            Exit::Failed(error)
                if matches!(
                    error.kind(),
                    ErrorKind::Session {
                        kind: session_runtime::ErrorKind::FenceLost
                    }
                ) =>
            {
                warn!(session = %session_id, "session actor lost its lease");
                fail(waiters);
            }
            Exit::OpenFailed(error) | Exit::Failed(error) => {
                warn!(session = %session_id, error = %error, "session actor failed");
                self.failed(session_id, waiters).await;
            }
            Exit::Lost => {
                warn!(session = %session_id, "session actor task was lost");
                self.failed(session_id, waiters).await;
            }
        }
    }

    /// Counts a failure and schedules a restart, or gives up past the limit.
    async fn failed(&mut self, session_id: SessionId, waiters: Waiters) {
        let parts = self.context.shared.config.parts();
        let (window, backoffs) = (parts.restart_window, parts.restart_backoff);
        let now = Instant::now();
        let history = self.failures.entry(session_id).or_default();
        history.retain(|at| now.duration_since(*at) < window);
        history.push_back(now);
        let attempt = history.len();
        match backoffs.get(attempt.saturating_sub(1)) {
            Some(backoff) => {
                info!(session = %session_id, attempt, "session actor restart scheduled");
                self.slots.insert(
                    session_id,
                    Slot::Backoff {
                        until: now + *backoff,
                    },
                );
                self.mark_unavailable(session_id, "session actor failed and is restarting")
                    .await;
                fail(waiters);
            }
            None => {
                self.give_up(session_id, waiters, "session actor failed repeatedly")
                    .await;
            }
        }
    }

    async fn give_up(&mut self, session_id: SessionId, waiters: Waiters, reason: &'static str) {
        self.slots.insert(session_id, Slot::Unavailable);
        // Recorded before waiters hear of it, so a refused caller reads it in the index.
        self.mark_unavailable(session_id, reason).await;
        fail(waiters);
    }

    /// Reopens sessions whose backoff has passed.
    pub(super) fn restart_due(&mut self, actors: &mut TaskOwner) {
        let now = Instant::now();
        let due: Vec<SessionId> = self
            .slots
            .iter()
            .filter(|(_, slot)| matches!(slot, Slot::Backoff { until } if *until <= now))
            .map(|(session_id, _)| *session_id)
            .collect();
        for session_id in due {
            self.slots.remove(&session_id);
            self.respawn(session_id, Vec::new(), actors);
        }
    }

    fn respawn(&mut self, session_id: SessionId, waiters: Waiters, actors: &mut TaskOwner) {
        match self.spawn(session_id, actors) {
            Ok((generation, token)) => {
                self.slots.insert(
                    session_id,
                    Slot::Opening {
                        generation,
                        token,
                        waiters,
                    },
                );
            }
            Err(error) => {
                warn!(session = %session_id, error = %error, "session actor not restarted");
                self.slots.insert(session_id, Slot::Unavailable);
                fail(waiters);
            }
        }
    }

    async fn mark_unavailable(&mut self, session_id: SessionId, reason: &'static str) {
        self.marked.insert(session_id);
        match AvailabilityReason::try_from(reason) {
            Ok(reason) => {
                self.mark(session_id, SessionAvailability::Unavailable(reason))
                    .await;
            }
            Err(error) => warn!(error = %error, "availability reason rejected"),
        }
    }

    async fn mark(&self, session_id: SessionId, availability: SessionAvailability) {
        let shared = &self.context.shared;
        match shared
            .call(
                shared
                    .store()
                    .set_session_availability(session_id, availability),
                "availability not recorded",
            )
            .await
        {
            Ok(_) => shared.feeds.bump(),
            Err(error) => warn!(session = %session_id, error = %error, "availability not recorded"),
        }
    }
}

fn notify(closed: Vec<super::Reply<()>>) {
    for waiter in closed {
        let _gone = waiter.send(Ok(()));
    }
}

fn fail(waiters: Waiters) {
    for waiter in waiters {
        let _gone = waiter.send(Err(Error::unavailable("session is unavailable")));
    }
}
