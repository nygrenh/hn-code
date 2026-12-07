//! The terminal's connection and conversation status.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Duration;

use client_present::re_exports::UtcOffset;
use client_present::{
    Case, master_name, master_phase, session_name, session_status, turn_phase, when,
};
use client_runtime::ClientSnapshot;
use client_runtime::re_exports::MasterId;
use client_state::re_exports::{SessionId, Timestamp};
use client_state::view::{Q, SessionStatus, WorkStatus};

use observe_base::tracing::warn;

pub(super) const CLOCK_INTERVAL: Duration = Duration::from_secs(60);

/// Clock values captured by the terminal shell and supplied to the formatter.
#[derive(Clone, Copy, Debug)]
pub(super) struct Clock {
    offset: UtcOffset,
}

impl Clock {
    pub(super) async fn sample() -> Self {
        // Await each lookup before scheduling another.
        let local = match tokio::task::spawn_blocking(UtcOffset::current_local_offset).await {
            Ok(Ok(offset)) => offset,
            Ok(Err(error)) => {
                warn!(%error, "local timezone unavailable, displaying UTC");
                UtcOffset::UTC
            }
            Err(error) => {
                warn!(%error, "local timezone lookup failed, displaying UTC");
                UtcOffset::UTC
            }
        };
        Self { offset: local }
    }

    fn when(self, now: Option<Timestamp>, at: Timestamp) -> String {
        now.map_or_else(
            || client_present::absolute(at, self.offset),
            |now| when(now, at, self.offset),
        )
    }
}

/// One line describing where the shown session stands.
pub(super) fn status_line(
    snapshot: &ClientSnapshot,
    master: MasterId,
    session: Q<SessionId>,
    clock: Clock,
    now: Option<Timestamp>,
) -> String {
    let connection = snapshot.connection(master);
    let label = connection.map_or("Master", |view| master_name(&view.label));
    let phase = connection.map_or_else(
        || String::from("waiting for connection"),
        |view| master_phase(view.phase, Some(master)).headline(Case::Lower),
    );
    let mut parts = vec![format!("{label}: {phase}")];
    if let Some(view) = snapshot.session(session) {
        parts.push(session_name(&view.title).to_owned());
        if let Some(work) = WorkStatus::of(view) {
            let phase = work.phase.map_or_else(
                || session_status(SessionStatus::Running).headline(Case::Lower),
                |phase| turn_phase(phase).headline(Case::Lower),
            );
            parts.push(format!("{phase} ({})", clock.when(now, work.since)));
        } else {
            parts.push(session_status(view.status).headline(Case::Lower));
        }
        if view.status == SessionStatus::Running {
            parts.push(String::from("Esc stop · Alt-Enter send during response"));
        }
    }
    parts.join(" · ")
}
