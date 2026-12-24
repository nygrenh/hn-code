//! Requests to the registry and the idle sweep.
use crate::prelude::*;

use id_base::SessionId;
use observe_base::tracing::debug;
use runtime_base::TaskOwner;
use session::SessionStatus;
use tokio::time::Instant;

use super::{Registry, Slot};
use crate::supervisor::{Activated, ActivityLease, CloseMode, Command, Reply};

impl Registry {
    pub(super) async fn on_command(&mut self, command: Command, actors: &mut TaskOwner) {
        match command {
            Command::Activate(session_id, reply) => self.activate(session_id, reply, actors),
            Command::Reopen(session_id, reply) => {
                self.failures.remove(&session_id);
                if matches!(
                    self.slots.get(&session_id),
                    Some(Slot::Unavailable | Slot::Backoff { .. })
                ) {
                    self.slots.remove(&session_id);
                    self.marked.insert(session_id);
                }
                self.activate(session_id, reply, actors);
            }
            Command::OpenActors(reply) => {
                let _gone = reply.send(self.open_actors());
            }
            Command::Close(session_id, mode, reply) => self.close_for(session_id, mode, reply),
            Command::Forget(session_id) => {
                if matches!(self.slots.get(&session_id), Some(Slot::Retired)) {
                    self.slots.remove(&session_id);
                }
                self.failures.remove(&session_id);
                self.marked.remove(&session_id);
                self.operations().sweep(|session| *session != session_id);
            }
            Command::Peek(session_id, reply) => {
                let handle = match self.slots.get(&session_id) {
                    Some(Slot::Running { handle, .. }) => Some(handle.clone()),
                    _ => None,
                };
                let _gone = reply.send(handle);
            }
            Command::RefreshContexts => {
                for slot in self.slots.values() {
                    if let Slot::Running { handle, .. } = slot
                        && let Err(error) = handle.refresh_context_usage()
                    {
                        debug!(error = %error, "context usage not refreshed");
                    }
                }
            }
        }
    }

    /// Closes an actor for archive or delete; `reply` fires once its task exited.
    fn close_for(&mut self, session_id: SessionId, mode: CloseMode, reply: Reply<()>) {
        if mode == CloseMode::Retire && self.operations().is_active(session_id) {
            let _gone = reply.send(Err(master_runtime_err!(
                Busy,
                "session has unresolved physical work"
            )));
            return;
        }
        match self.slots.remove(&session_id) {
            Some(Slot::Running {
                generation, token, ..
            }) => {
                token.cancel();
                self.slots.insert(
                    session_id,
                    Slot::Closing {
                        generation,
                        waiters: Vec::new(),
                        closed: vec![reply],
                        mode,
                    },
                );
            }
            Some(Slot::Opening {
                generation,
                token,
                waiters,
            }) => {
                token.cancel();
                self.slots.insert(
                    session_id,
                    Slot::Closing {
                        generation,
                        waiters,
                        closed: vec![reply],
                        mode,
                    },
                );
            }
            Some(Slot::Closing {
                generation,
                waiters,
                mut closed,
                mode: current,
            }) => {
                closed.push(reply);
                let mode = if mode == CloseMode::Retire {
                    mode
                } else {
                    current
                };
                self.slots.insert(
                    session_id,
                    Slot::Closing {
                        generation,
                        waiters,
                        closed,
                        mode,
                    },
                );
            }
            previous @ (Some(Slot::Backoff { .. } | Slot::Unavailable | Slot::Retired) | None) => {
                match mode {
                    CloseMode::Retire => {
                        self.slots.insert(session_id, Slot::Retired);
                    }
                    CloseMode::Evict => {
                        if let Some(previous) = previous {
                            self.slots.insert(session_id, previous);
                        }
                    }
                }
                let _gone = reply.send(Ok(()));
            }
        }
    }

    fn activate(&mut self, session_id: SessionId, reply: Reply<Activated>, actors: &mut TaskOwner) {
        match self.slots.get_mut(&session_id) {
            Some(Slot::Running {
                handle,
                lease,
                last_used,
                ..
            }) => {
                *last_used = Instant::now();
                let _gone = reply.send(Ok(Activated {
                    handle: handle.clone(),
                    lease: lease.clone(),
                }));
            }
            Some(Slot::Opening { waiters, .. } | Slot::Closing { waiters, .. }) => {
                waiters.push(reply);
            }
            Some(Slot::Backoff { .. } | Slot::Unavailable) => {
                let _gone = reply.send(Err(Error::unavailable("session is unavailable")));
            }
            Some(Slot::Retired) => {
                let _gone = reply.send(Err(Error::session_gone()));
            }
            None => {
                if self.open_actors() >= self.context.shared.config.parts().max_open_sessions {
                    // Closing remains counted until its actor exits. Do not start a new actor
                    // while eviction is in flight: the capacity is a hard upper bound.
                    self.evict_one();
                    let _gone =
                        reply.send(Err(master_runtime_err!(Busy, "too many open sessions")));
                    return;
                }
                match self.spawn(session_id, actors) {
                    Ok((generation, token)) => {
                        self.slots.insert(
                            session_id,
                            Slot::Opening {
                                generation,
                                token,
                                waiters: vec![reply],
                            },
                        );
                    }
                    Err(error) => {
                        let _gone = reply.send(Err(error));
                    }
                }
            }
        }
    }

    /// Closes actors idle for `actor_idle_close` that nobody holds a lease on.
    pub(super) fn sweep_idle(&mut self) {
        let idle_close = self.context.shared.config.parts().actor_idle_close;
        let now = Instant::now();
        let mut due = Vec::new();
        for (session_id, slot) in &mut self.slots {
            let Slot::Running {
                handle,
                lease,
                last_used,
                seen_version,
                ..
            } = slot
            else {
                continue;
            };
            // Idle time counts from the last work, not from the last activation.
            let version = handle.status().current().summary_version;
            if !is_idle(handle, lease) || version != *seen_version {
                *seen_version = version;
                *last_used = now;
            } else if now.duration_since(*last_used) >= idle_close {
                due.push(*session_id);
            }
        }
        for session_id in due {
            self.close(session_id);
        }
    }

    /// Closes the least recently used idle actor to make room.
    fn evict_one(&mut self) {
        let oldest = self
            .slots
            .iter()
            .filter_map(|(session_id, slot)| match slot {
                Slot::Running {
                    handle,
                    lease,
                    last_used,
                    ..
                } if is_idle(handle, lease) => Some((*last_used, *session_id)),
                _ => None,
            })
            .min();
        if let Some((_, session_id)) = oldest {
            self.close(session_id);
        }
    }

    fn close(&mut self, session_id: SessionId) {
        if let Some(Slot::Running {
            generation, token, ..
        }) = self.slots.remove(&session_id)
        {
            token.cancel();
            self.slots.insert(
                session_id,
                Slot::Closing {
                    generation,
                    waiters: Vec::new(),
                    closed: Vec::new(),
                    mode: CloseMode::Evict,
                },
            );
        }
    }
}

fn is_idle(handle: &session_runtime::SessionHandle, lease: &ActivityLease) -> bool {
    !ActivityLease::is_shared(lease)
        && matches!(
            handle.status().current().status,
            SessionStatus::Idle | SessionStatus::Error(_)
        )
}
