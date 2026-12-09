//! Live state: runtime messages, per-session subscriptions and user intents.
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::SessionId;
use client_state::view::{
    ClientEvent, Delivery, DeltaPreference, FollowMode, Intent, IntentId, Mutation, Q, StopRequest,
};
use iced::Task;
use iced::widget::text_editor;

use crate::live::Live;

use super::{App, Cause, LocalOperation, Message, Retry, Severity};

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

impl LinkDown {
    pub(crate) fn wording(&self) -> client_present::Wording {
        use client_present::Wording;
        match self {
            Self::Startup(error) => {
                Wording::label("The app could not start").with_detail(error.to_string())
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
                self.sink = Some(Arc::new(live.clone()));
                self.link = Link::Live(live);
                self.onboarding.enabled = true;
                self.refresh_masters();
                self.open_active();
            }
            Message::Started(Err(reason)) => {
                self.onboarding.enabled = false;
                let reason = LinkDown::Startup(reason);
                self.link = Link::Down(reason.clone());
                self.notice(Severity::Error, Cause::Link(reason), None);
            }
            Message::Snapshot(model) => self.snapshot(model),
            Message::Client(event) => self.client_event(event),
            Message::RuntimeNotice(cause, master) => self.notice(Severity::Error, cause, master),
            Message::RuntimeStopped => {
                self.sink = None;
                self.onboarding.enabled = false;
                self.link = Link::Down(LinkDown::Stopped);
                self.notice(Severity::Error, Cause::Link(LinkDown::Stopped), None);
            }
            Message::Send => self.send(),
            Message::Stop => self.stop(),
            Message::RestoreDraft { session, draft } => self.restore_draft(session, draft),
            Message::DiscardDraft { session, draft } => {
                self.submit(Intent::DiscardFailedDraft { session, draft });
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
        self.notify.drop_answered(&self.model);
        if self.active.is_none()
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
        let master = match &event {
            ClientEvent::OutboxVolatile { master }
            | ClientEvent::UpgradeRequiredByFrame { master, .. }
            | ClientEvent::Protocol { master, .. } => Some(*master),
            ClientEvent::IntegrityFailed { session, .. }
            | ClientEvent::UpgradeRequired { session, .. }
            | ClientEvent::SessionGone { session } => Some(session.master()),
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
        };
        self.notice(Severity::Warning, Cause::Client(Box::new(event)), master);
    }

    fn restore_draft(&mut self, session: Q<SessionId>, id: IntentId) {
        if self.active != Some(session) || !self.input.text().trim().is_empty() {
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
        let open = Intent::OpenSession {
            session: id,
            deltas: DeltaPreference::On,
            follow: FollowMode::Live,
        };
        if let Err(error) = sink.submit(open) {
            self.local_notice(
                LocalOperation::OpenSession,
                error,
                Some(Retry::OpenSession(id)),
            );
            return;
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
        let sink = self.sink.as_ref()?;
        match sink.submit(intent) {
            Ok(id) => Some(id),
            Err(error) => {
                self.local_notice(LocalOperation::Submit, error, None);
                None
            }
        }
    }

    fn send(&mut self) {
        if !self.can_send() {
            return;
        }
        let Some(session) = self.active else { return };
        let markdown = self.input.text().trim().to_owned();
        let intent = Intent::Mutate(Mutation::SendTurn {
            session,
            markdown,
            overrides: self.turn_overrides(session),
            delivery: Delivery::NextTurn,
        });
        if self.submit(intent) {
            self.input = text_editor::Content::new();
            self.follow = true;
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

    /// Ends the runtime before the window closes; nothing is sent afterwards.
    pub(crate) fn shutdown(&mut self) -> Task<Message> {
        self.sink = None;
        match std::mem::replace(&mut self.link, Link::Down(LinkDown::Closing)) {
            Link::Live(live) => Task::perform(live.shutdown(), |()| Message::Noop),
            other => {
                self.link = other;
                Task::none()
            }
        }
    }

    fn set_input(&mut self, text: &str) {
        self.input = text_editor::Content::with_text(text);
        self.input
            .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
    }
}
