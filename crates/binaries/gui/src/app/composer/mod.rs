//! What the composer and the empty states can offer right now.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::SessionId;
use client_state::view::{
    ItemState, MasterPhase, Mode, MutationKind, OutboxState, PendingState, Q, SessionStatus,
    SyncState, Target, TurnPhase, WorkStatus,
};

use crate::model::phase_text;
use crate::projects::{ModeChoice, Offers, ProfileChoice};

use super::{App, Link};

impl App {
    /// Whether the composer text can be sent to the active session.
    pub(crate) fn can_send(&self) -> bool {
        self.sink.is_some()
            && self.active.is_some()
            && !self.choice_covers()
            && !self.input.text().trim().is_empty()
    }

    /// Whether a question stands in place of the message field, which keeps its draft.
    pub(crate) fn choice_covers(&self) -> bool {
        let view = self.active.and_then(|id| self.model.transcript(id));
        view.is_some_and(|view| client_present::choice_open(view).is_some())
    }

    /// Whether the active session has work a stop would reach.
    pub(crate) fn can_stop(&self) -> bool {
        self.stop_blocked().is_none()
    }

    /// Keep a disabled Stop visible while its request is unresolved.
    pub(crate) fn show_stop(&self) -> bool {
        matches!(
            self.stop_control(),
            StopControl::Ready | StopControl::Request(_) | StopControl::Stopping
        )
    }

    pub(super) fn stop_blocked(&self) -> Option<&'static str> {
        match self.stop_control() {
            StopControl::Ready => None,
            StopControl::NoSession => Some("Select a session to stop its work"),
            StopControl::NoRuntime => Some("Start a connection before stopping work"),
            StopControl::NoWork => Some("There is no work to stop"),
            StopControl::Request(OutboxState::Pending) => Some("Waiting to send the stop request"),
            StopControl::Request(OutboxState::Sent) | StopControl::Stopping => {
                Some("Work is already stopping")
            }
            StopControl::Request(OutboxState::Uncertain) => Some("Waiting for stop confirmation"),
            StopControl::Request(OutboxState::Conflict) => Some("The stop request needs attention"),
        }
    }

    fn stop_control(&self) -> StopControl {
        let Some(id) = self.active else {
            return StopControl::NoSession;
        };
        if self.sink.is_none() {
            return StopControl::NoRuntime;
        }
        if let Some(state) = self.composer_pending(id, ComposerAction::Stop) {
            return StopControl::Request(state);
        }
        if let Some(view) = self.model.transcript(id) {
            if let Some(work) = WorkStatus::of(view) {
                return if work.phase == Some(TurnPhase::Stopping) {
                    StopControl::Stopping
                } else {
                    StopControl::Ready
                };
            }
            if let Some(run) = view.summaries.running() {
                let row = self.model.queue(id).and_then(|queue| queue.row(run.item));
                return if row.is_some_and(|row| row.item.state == ItemState::Stopping) {
                    StopControl::Stopping
                } else {
                    StopControl::Ready
                };
            }
            if view.sync == SyncState::Live {
                return StopControl::NoWork;
            }
        }
        if self.model.row(id).is_some_and(|row| {
            matches!(
                row.status,
                SessionStatus::Running | SessionStatus::AwaitingApproval
            )
        }) {
            StopControl::Ready
        } else {
            StopControl::NoWork
        }
    }

    fn composer_pending(
        &self,
        session: Q<SessionId>,
        action: ComposerAction,
    ) -> Option<OutboxState> {
        let target = Target::Session(session);
        let kind = action.kind();
        let row = self
            .model
            .snapshot
            .master(session.master())
            .and_then(|master| {
                master
                    .outbox()
                    .iter()
                    .rev()
                    .find(|row| row.target == target && row.kind == kind)
            });
        if let Some(row) = row {
            return Some(row.state);
        }
        let pending = self
            .model
            .pending_for(target)
            .filter(|pending| pending.kind == kind)?;
        Some(match pending.state {
            PendingState::Queued => OutboxState::Pending,
            PendingState::InFlight => OutboxState::Sent,
            PendingState::Uncertain => OutboxState::Uncertain,
            PendingState::Conflict(_) => OutboxState::Conflict,
        })
    }

    /// The composer's connection hint and current Send or Stop status.
    #[cfg(test)]
    pub(crate) fn composer_status(&self) -> String {
        self.composer_note().0
    }

    /// [`Self::composer_status`], and whether it only restates a healthy connection.
    pub(crate) fn composer_note(&self) -> (String, bool) {
        if let Some(session) = self.active {
            if let Some(state) = self.composer_pending(session, ComposerAction::Stop) {
                return (ComposerAction::Stop.label(state).into(), false);
            }
            if self
                .model
                .transcript(session)
                .and_then(WorkStatus::of)
                .is_some_and(|work| work.phase == Some(TurnPhase::Stopping))
            {
                return (ComposerAction::Stop.label(OutboxState::Sent).into(), false);
            }
            if let Some(state) = self.composer_pending(session, ComposerAction::Send) {
                return (ComposerAction::Send.label(state).into(), false);
            }
        }
        if let Some((_, error)) = self
            .send_failure
            .as_ref()
            .filter(|(s, _)| Some(*s) == self.active)
        {
            return (format!("Not sent: {error}. The draft is kept"), false);
        }
        if let Some(session) = self.active
            && self.catalog.offers_failure.contains_key(&session.master())
        {
            return ("Model profiles could not be refreshed".into(), false);
        }
        match &self.link {
            Link::Demo => ("Demo content; nothing is sent".into(), true),
            Link::Starting => ("Starting hn-code…".into(), false),
            Link::Down(reason) => (reason.wording().headline.into_owned(), false),
            Link::Live(_) => self
                .active
                .and_then(|id| self.model.master(id.master()))
                .map_or_else(
                    || ("No session selected".into(), true),
                    |m| {
                        let healthy = m.phase == MasterPhase::Ready;
                        (format!("{}: {}", m.label, phase_text(m.phase)), healthy)
                    },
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

    /// The active session's own model, by name, once both are known.
    pub(crate) fn default_profile_name(&self) -> Option<String> {
        let id = self
            .active
            .and_then(|id| self.model.transcript(id))?
            .default_profile?;
        self.active_offers()?
            .profiles
            .iter()
            .find(|profile| *profile.id.id() == id)
            .map(|profile| profile.name.clone())
    }
}

enum StopControl {
    Ready,
    NoSession,
    NoRuntime,
    NoWork,
    Request(OutboxState),
    Stopping,
}

#[derive(Clone, Copy)]
enum ComposerAction {
    Send,
    Stop,
}

impl ComposerAction {
    const fn kind(self) -> MutationKind {
        match self {
            Self::Send => MutationKind::SendTurn,
            Self::Stop => MutationKind::Stop,
        }
    }

    const fn label(self, state: OutboxState) -> &'static str {
        match (self, state) {
            (Self::Send, OutboxState::Pending) => "Waiting to send",
            (Self::Send, OutboxState::Sent) => "Sending…",
            (Self::Send, OutboxState::Uncertain) => "Waiting for confirmation",
            (Self::Send, OutboxState::Conflict) => "Message needs attention",
            (Self::Stop, OutboxState::Pending) => "Stop requested, waiting to send",
            (Self::Stop, OutboxState::Sent) => "Stopping…",
            (Self::Stop, OutboxState::Uncertain) => "Waiting for stop confirmation",
            (Self::Stop, OutboxState::Conflict) => "Stop needs attention",
        }
    }
}
