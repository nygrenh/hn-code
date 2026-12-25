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
use client_state::view::{Q, SessionStatus, SessionView, WorkStatus};

use observe_base::tracing::warn;

pub(super) const CLOCK_INTERVAL: Duration = Duration::from_secs(60);

/// Clock values captured by the terminal shell and supplied to the formatter.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Clock {
    offset: UtcOffset,
}

impl Clock {
    #[cfg(test)]
    pub(crate) const UTC: Self = Self {
        offset: UtcOffset::UTC,
    };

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

    pub(super) const fn offset(self) -> UtcOffset {
        self.offset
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
        let steering = snapshot
            .queue(session)
            .is_some_and(|queue| queue.steer_waits());
        parts.extend(session_parts(view, steering, clock, now));
    }
    parts.join("   ")
}

/// The parts about one session; `steering` when a message waits for the running response.
pub(crate) fn session_parts(
    view: &SessionView,
    steering: bool,
    clock: Clock,
    now: Option<Timestamp>,
) -> Vec<String> {
    let mut parts = vec![session_name(&view.title).to_owned()];
    if let Some(work) = WorkStatus::of(view) {
        let phase = match (work.summary, work.phase) {
            (Some(_), _) => client_present::working_now(work).headline(Case::Lower),
            (None, Some(phase)) => turn_phase(phase, work.ahead).headline(Case::Lower),
            (None, None) => session_status(SessionStatus::Running).headline(Case::Lower),
        };
        let phase = phase.trim_end_matches('…');
        parts.push(format!("{phase} ({})", clock.when(now, work.since)));
    } else if let Some(run) = view.summaries.running() {
        let since = clock.when(now, run.started_at);
        let wait = client_present::summary_wait(run);
        let wait = wait.map_or_else(String::new, |wait| {
            format!(": {}", wait.headline(Case::Lower))
        });
        parts.push(format!("summarising earlier messages{wait} ({since})"));
    } else {
        parts.push(session_status(view.status).headline(Case::Lower));
    }
    if let Some(ahead) = view.ahead.as_deref() {
        let waiting = (!ahead.approvals.is_empty()).then(|| client_present::waiting_ahead(ahead));
        let facts = waiting
            .into_iter()
            .chain(client_present::running_ahead(ahead));
        parts.extend(facts.map(|fact| format!("{fact} (catching up)")));
    }
    if let Some((usage, freshness)) = view.context_usage() {
        parts.push(client_present::context_usage(usage, freshness).status);
    }
    if steering && client_present::runs_script(view) {
        parts.push(client_present::steer_pending().to_owned());
    } else if view.summaries.running().is_some() {
        parts.push(String::from("Esc stop"));
    } else if view.status == SessionStatus::Running {
        parts.push(String::from("Esc stop   Alt-Enter send during response"));
    }
    parts
}
