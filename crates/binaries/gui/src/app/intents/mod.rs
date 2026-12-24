//! Live state: runtime messages, per-session subscriptions and user intents.
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::SessionId;
use client_state::view::{
    ClientEvent, Delivery, DeltaPreference, Fetch, FollowMode, Intent, IntentId, IntentReply,
    Mutation, Q, ReadRequest, StopRequest, SyncState,
};
use iced::Task;
use iced::widget::text_editor;

use crate::live::Live;

use super::feedback::{AppTrouble, Event};
use super::{App, LocalOperation, Message};

/// Sessions followed at once; the least recently shown is closed first.
pub(crate) const MAX_OPEN: usize = 8;
/// Whether and how the window is backed by a client runtime.
#[derive(Clone, Debug)]
pub(crate) enum Link {
    /// Sample content; nothing is sent.
    Demo,
    /// The runtime is starting.
    Starting,
    /// The runtime is running.
    Live(Live),
    /// No runtime, with the reason shown to the user.
    Down(LinkDown),
}

#[derive(Clone, Debug)]
pub(crate) enum LinkDown {
    Startup(Arc<Error>),
    MissingConfig,
    Stopped,
    Closing,
}

/// The error's message plus the innermost cause, so the real reason shows.
fn startup_reason(error: &Error) -> String {
    let mut cause: &(dyn std::error::Error + 'static) = error;
    while let Some(next) = cause.source() {
        cause = next;
    }
    let message = error.to_string();
    let root = cause.to_string();
    if root == message {
        message
    } else {
        format!("{message}: {root}")
    }
}

impl LinkDown {
    pub(crate) fn wording(&self) -> client_present::Wording {
        use client_present::Wording;
        match self {
            Self::Startup(error) => {
                Wording::label("The app could not start").with_detail(startup_reason(error))
            }
            Self::MissingConfig => Wording::label("The app could not find a configuration folder"),
            Self::Stopped => {
                Wording::label("The app stopped").with_detail("Reopen hn-code to reconnect.")
            }
            Self::Closing => Wording::label("Closing"),
        }
    }
}

impl App {
    /// Applies a runtime message or a user intent.
    pub(crate) fn live_update(&mut self, message: Message) {
        match message {
            Message::Started(Ok(live)) => {
                self.set_live_sink(Arc::new(live.clone()));
                self.link = Link::Live(live);
                self.refresh_masters();
                if !self.close.frozen {
                    self.open_active();
                }
            }
            Message::Started(Err(reason)) => {
                let reason = LinkDown::Startup(reason);
                self.link = Link::Down(reason.clone());
                self.report(Event::App(AppTrouble::Link(reason)));
            }
            Message::Snapshot(model) => self.snapshot(model),
            Message::Client(event) => self.client_event(event),
            Message::Report(event) => self.report(event),
            Message::RuntimeStopped => {
                self.sink = None;
                self.link = Link::Down(LinkDown::Stopped);
                self.report(Event::App(AppTrouble::Link(LinkDown::Stopped)));
            }
            Message::Send => self.send(),
            Message::Stop => self.stop(),
            Message::RestoreDraft { session, draft } => self.restore_draft(session, draft),
            Message::DiscardDraft { session, draft } => {
                self.ask_destructive(super::layers::Destructive::DiscardFailedDraft(
                    session, draft,
                ));
            }
            _ => {}
        }
    }

    fn snapshot(&mut self, mut model: Arc<crate::model::Model>) {
        Arc::make_mut(&mut model).label_sessions(self.clock.offset);
        self.model = model;
        if let Some(((session, approval), _)) = self.layers.approval_editor()
            && self.model.transcript(*session).is_some_and(|view| {
                !view
                    .pending_approvals()
                    .any(|(_, _, pending)| pending.id == *approval)
            })
        {
            self.layers.set_approval_editor(None);
        }
        self.restore_active_from_snapshot();
        if self.active.is_none()
            && self.restored_active.is_none()
            && let Some(newest) = self.model.newest()
        {
            self.switch_to(newest);
        }
        self.open_active();
    }

    fn client_event(&mut self, event: ClientEvent) {
        if let ClientEvent::SessionGone { session } = event {
            self.opened.retain(|open| *open != session);
        }
        match &event {
            ClientEvent::OutboxVolatile { .. }
            | ClientEvent::UpgradeRequiredByFrame { .. }
            | ClientEvent::Protocol { .. }
            | ClientEvent::IntegrityFailed { .. }
            | ClientEvent::UpgradeRequired { .. }
            | ClientEvent::SessionGone { .. } => {}
            ClientEvent::Connection { .. }
            | ClientEvent::PairingRequired { .. }
            | ClientEvent::Paired { .. }
            | ClientEvent::PairingFailed { .. }
            | ClientEvent::CacheLoaded { .. }
            | ClientEvent::Intent { .. }
            | ClientEvent::SessionListChanged { .. }
            | ClientEvent::Session { .. }
            | ClientEvent::Attention { .. }
            | ClientEvent::Notify(_)
            | ClientEvent::QueueChanged { .. } => return,
        }
        self.report(Event::Client(Box::new(event)));
    }

    fn restore_draft(&mut self, session: Q<SessionId>, id: IntentId) {
        if self.active != Some(session) || !self.input.text().is_empty() {
            return;
        }
        let draft = self
            .model
            .failed_drafts(session)
            .find(|draft| draft.intent == id)
            .map(|draft| Arc::clone(&draft.text));
        if let Some(text) = draft {
            self.set_input(&text);
        }
    }

    /// Reads the active session's rules again, so the composer shows what applies.
    pub(crate) fn refresh_permissions(&mut self) {
        if let (Some(id), Some(sink)) = (self.active, &self.sink)
            && let Err(error) = sink.submit(Intent::Read(ReadRequest::GetSession(id)))
        {
            tracing::warn!(%error, "session rules not read");
        }
    }

    /// Asks where the scratch folder is when the active session comes live without it, as
    /// after a lost connection or a transcript read anew.
    pub(crate) fn scratch_root_sync(&mut self, previous: &crate::model::Model) {
        let Some(id) = self.active else { return };
        let live = |model: &crate::model::Model| {
            let view = model.transcript(id)?;
            (view.sync == SyncState::Live).then(|| view.scratch_root.is_some())
        };
        if live(&self.model) == Some(false)
            && live(previous).is_none()
            && self.model.remote(&ReadRequest::GetSession(id)).fetch != Fetch::InFlight
        {
            self.refresh_permissions();
        }
    }

    /// What the active session may do without asking, once its rules were read.
    pub(crate) fn session_permissions(&self) -> Option<client_state::view::SessionPermissions> {
        let id = self.active?;
        match self
            .model
            .remote(&ReadRequest::GetSession(id))
            .value
            .as_deref()
        {
            Some(IntentReply::SessionDetail(detail)) => {
                Some(detail.permissions(self.active_environment(id)))
            }
            _ => None,
        }
    }

    /// Follows the active session's transcript with live deltas.
    pub(crate) fn open_active(&mut self) {
        let (Some(id), Some(sink)) = (self.active, self.sink.clone()) else {
            return;
        };
        if let Some(at) = self.opened.iter().position(|open| *open == id) {
            self.opened.remove(at);
            self.opened.push_back(id);
            return;
        }
        self.refresh_permissions();
        let open = Intent::OpenSession {
            session: id,
            deltas: DeltaPreference::On,
            follow: FollowMode::Live,
        };
        if let Err(error) = sink.submit(open) {
            self.open_failure = Some((id, Arc::new(error)));
            return;
        }
        if self
            .open_failure
            .as_ref()
            .is_some_and(|(failed, _)| *failed == id)
        {
            self.open_failure = None;
        }
        self.opened.push_back(id);
        while self.opened.len() > MAX_OPEN {
            if let Some(old) = self.opened.pop_front()
                && let Err(error) = sink.submit(Intent::CloseSession(old))
            {
                tracing::warn!(%error, "session not closed");
            }
        }
    }

    pub(crate) fn submit(&mut self, intent: Intent) -> bool {
        self.submit_id(intent).is_some()
    }

    /// Sends an intent and returns its identity for the open flow, if needed.
    pub(crate) fn submit_id(&mut self, intent: Intent) -> Option<IntentId> {
        self.sink.as_ref()?;
        match self.try_submit(intent) {
            Ok(id) => Some(id),
            Err(error) => {
                self.report(Event::local(LocalOperation::Submit, error));
                None
            }
        }
    }

    /// Sends an intent; the caller shows a failure where the action was taken.
    pub(crate) fn try_submit(&mut self, intent: Intent) -> Result<IntentId, Error> {
        let Some(sink) = self.sink.as_ref() else {
            return Err(gui_err!(Runtime, "not connected"));
        };
        self.logo.watch.intent(&intent, std::time::Instant::now());
        sink.submit(intent)
    }

    fn send(&mut self) {
        if !self.can_send() {
            return;
        }
        let Some(session) = self.active else { return };
        let markdown = self.input.text().trim().to_owned();
        if let Some(ask) = client_present::summarise_text(&markdown) {
            let sent = self.summarise_typed(session, ask);
            self.sent(session, sent);
            return;
        }
        let intent = Intent::Mutate(Mutation::SendTurn {
            session,
            markdown,
            overrides: self.turn_overrides(session),
            delivery: Delivery::NextTurn,
        });
        let sent = self.try_submit(intent);
        self.sent(session, sent);
    }

    /// Empties the composer once its text was sent, or says why it was not.
    fn sent(&mut self, session: Q<SessionId>, sent: Result<IntentId, Error>) {
        match sent {
            Ok(_) => {
                self.send_failure = None;
                self.input = text_editor::Content::new();
                self.scroll.jump_to_end();
            }
            Err(error) => self.send_failure = Some((session, Arc::new(error))),
        }
    }

    fn stop(&mut self) {
        let Some(session) = self.active.filter(|_| self.can_stop()) else {
            return;
        };
        let intent = Intent::Mutate(Mutation::Stop {
            session,
            request: StopRequest::RunningTurn,
        });
        self.submit(intent);
    }

    fn set_input(&mut self, text: &str) {
        self.input = text_editor::Content::with_text(text);
        self.input
            .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_failure_shows_its_root_cause() {
        let io = std::io::Error::other("database disk image is malformed");
        let error = gui_err!(
            LocalStore,
            "local database /x/client.db cannot be opened",
            io
        );
        let detail = LinkDown::Startup(Arc::new(error)).wording().detail;
        assert_eq!(
            detail.as_deref(),
            Some("local database /x/client.db cannot be opened: database disk image is malformed")
        );
    }
}
