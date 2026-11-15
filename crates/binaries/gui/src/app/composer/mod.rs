//! What the composer and the empty states can offer right now.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{SessionStatus, TurnState};

use crate::model::phase_text;

use super::{App, Link};

impl App {
    /// Whether the composer text can be sent to the active session.
    pub(crate) fn can_send(&self) -> bool {
        self.sink.is_some() && self.active.is_some() && !self.input.text().trim().is_empty()
    }

    /// Whether the active session has work a stop would reach.
    pub(crate) fn can_stop(&self) -> bool {
        let Some(id) = self.active.filter(|_| self.sink.is_some()) else {
            return false;
        };
        let running_turn = self.model.transcript(id).is_some_and(|view| {
            view.active_turns()
                .any(|turn| matches!(turn.state, TurnState::Running { .. }))
        });
        let busy = self.model.row(id).is_some_and(|row| {
            matches!(
                row.status,
                SessionStatus::Running | SessionStatus::AwaitingApproval
            )
        });
        running_turn || busy
    }

    /// The composer's connection hint.
    pub(crate) fn composer_status(&self) -> String {
        match &self.link {
            Link::Demo => "Demo content; nothing is sent".into(),
            Link::Starting => "Starting the client…".into(),
            Link::Down(reason) => format!("Client not running ({reason})"),
            Link::Live(_) => self
                .active
                .and_then(|id| self.model.master(id.master()))
                .map_or_else(
                    || "No session selected".into(),
                    |m| format!("{} · {}", m.label, phase_text(m.phase)),
                ),
        }
    }

    /// Whether the runtime runs without any paired master.
    pub(crate) fn no_master(&self) -> bool {
        matches!(&self.link, Link::Live(live) if live.registered() == 0)
            && self.model.masters.is_empty()
    }
}
