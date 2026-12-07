//! What the composer and the empty states can offer right now.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{Mode, MutationKind, PendingState, SessionStatus, Target, WorkStatus};

use crate::model::phase_text;
use crate::projects::{ModeChoice, Offers, ProfileChoice};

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
        let running_turn = self.model.transcript(id).and_then(WorkStatus::of).is_some();
        if self
            .model
            .pending_for(Target::Session(id))
            .is_some_and(|pending| pending.kind == MutationKind::Stop)
        {
            return false;
        }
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
        if let Some(pending) = self
            .active
            .and_then(|id| self.model.pending_for(Target::Session(id)))
        {
            return match pending.state {
                PendingState::InFlight if pending.kind == MutationKind::Stop => "Stopping…",
                PendingState::InFlight => "Sending…",
                PendingState::Queued => "Waiting to send",
                PendingState::Uncertain => "Waiting for confirmation",
                PendingState::Conflict(_) => "A change needs your attention",
            }
            .into();
        }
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

    /// The active session's own mode, once its transcript is open.
    fn session_mode(&self) -> Option<Mode> {
        self.active
            .and_then(|id| self.model.transcript(id))
            .map(|view| view.mode)
    }

    fn active_offers(&self) -> Option<&Offers> {
        self.active
            .and_then(|id| self.catalog.offers.get(&id.master()))
    }

    /// Mode picker entries and the selected one; no entries until the
    /// session's master reported its modes.
    pub(crate) fn mode_picker(&self) -> (Vec<ModeChoice>, ModeChoice) {
        let session = self.session_mode();
        let overrides = self
            .active
            .map(|id| self.catalog.overrides(id))
            .unwrap_or_default();
        let choices = self
            .active_offers()
            .map(|offers| offers.mode_choices(session))
            .unwrap_or_default();
        (choices, Offers::mode_selected(overrides, session))
    }

    /// Model picker entries and the selected one; no entries until the
    /// session's master listed its profiles.
    pub(crate) fn profile_picker(&self) -> (Vec<ProfileChoice>, ProfileChoice) {
        let overrides = self
            .active
            .map(|id| self.catalog.overrides(id))
            .unwrap_or_default();
        self.active_offers().map_or_else(
            || (Vec::new(), ProfileChoice::Default),
            |offers| (offers.profile_choices(), offers.profile_selected(overrides)),
        )
    }
}
