//! Live state: runtime messages, per-session subscriptions and user intents.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{ApprovalId, SessionId};
use client_state::view::{
    ApprovalDecision, ClientEvent, Delivery, DeltaPreference, FollowMode, Intent, IntentFailure,
    IntentStatus, Mutation, Q, StopRequest, TurnOverrides,
};
use iced::Task;
use iced::widget::text_editor;

use crate::live::Live;

use super::{App, Message};

/// Sessions followed at once; the least recently shown is closed first.
pub(crate) const MAX_OPEN: usize = 8;
/// Intents whose outcome is still tracked; the oldest is forgotten first.
pub(crate) const MAX_PENDING: usize = 256;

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
    Down(String),
}

/// What a tracked intent was for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Pending {
    /// A message; its text comes back to the composer if it fails.
    Send(Q<SessionId>, String),
    /// A stop.
    Stop(Q<SessionId>),
    /// An approval answer.
    Respond(Q<SessionId>, ApprovalId),
}

impl App {
    /// Applies a runtime message or a user intent.
    pub(crate) fn live_update(&mut self, message: Message) {
        match message {
            Message::Started(Ok(live)) => {
                self.sink = Some(Arc::new(live.clone()));
                self.link = Link::Live(live);
                self.open_active();
            }
            Message::Started(Err(reason)) => {
                self.notice = Some(format!("The client did not start: {reason}"));
                self.link = Link::Down(reason);
            }
            Message::Snapshot(model) => self.snapshot(model),
            Message::Client(event) => self.client_event(event),
            Message::RuntimeNotice(text) => self.notice = Some(text),
            Message::RuntimeStopped => {
                self.sink = None;
                self.link = Link::Down("the client stopped".into());
                self.notice = Some("The client stopped; reopen Tau to reconnect".into());
            }
            Message::Send => self.send(),
            Message::Stop => self.stop(),
            Message::Approve(session, approval) => {
                self.respond(session, approval, ApprovalDecision::Approve);
            }
            Message::Deny(session, approval) => {
                let deny = ApprovalDecision::Deny {
                    reason: String::new(),
                };
                self.respond(session, approval, deny);
            }
            Message::DismissToast(id) => drop(self.toasts.dismiss(id)),
            Message::OpenToast(id) => {
                if let Some(toast) = self.toasts.dismiss(id) {
                    self.switch_to(toast.session);
                    self.open_active();
                }
            }
            _ => {}
        }
    }

    fn snapshot(&mut self, model: Arc<crate::model::Model>) {
        self.model = model;
        let model = Arc::clone(&self.model);
        // Answered approvals stop showing "Answering…" once resolved.
        self.responding.retain(|(session, approval)| {
            model.transcript(*session).is_none_or(|view| {
                view.pending_approvals()
                    .any(|(_, _, pending)| pending.id == *approval)
            })
        });
        if self.active.is_none()
            && let Some(newest) = self.model.newest()
        {
            self.switch_to(newest);
        }
        self.open_active();
    }

    fn client_event(&mut self, event: ClientEvent) {
        match event {
            ClientEvent::Notify(n) => drop(self.toasts.push(&n, &self.model)),
            ClientEvent::Intent { id, status } => {
                let failure = match status {
                    IntentStatus::Completed(_) => None,
                    IntentStatus::Failed(failure) => Some(failure),
                    _ => return,
                };
                if let Some(pending) = self.pending.remove(&id)
                    && let Some(failure) = failure
                {
                    self.intent_failed(pending, &failure);
                }
            }
            ClientEvent::PairingRequired { master } => {
                let label = self
                    .model
                    .master(master)
                    .map_or_else(|| master.to_string(), |m| m.label.clone());
                self.notice = Some(format!(
                    "{label} does not know this device; pair again with `tau masters add`"
                ));
            }
            ClientEvent::SessionGone { session } => {
                self.opened.retain(|open| *open != session);
                self.notice = Some(format!("{} is no longer available", self.title(session)));
            }
            ClientEvent::IntegrityFailed { session, .. } => {
                self.notice = Some(format!(
                    "The history of {} failed verification",
                    self.title(session)
                ));
            }
            ClientEvent::UpgradeRequired { session, .. } => {
                self.notice = Some(format!("{} needs a newer Tau", self.title(session)));
            }
            _ => {}
        }
    }

    fn intent_failed(&mut self, pending: Pending, failure: &IntentFailure) {
        match pending {
            Pending::Send(session, text) => {
                if self.active == Some(session) && self.input.text().trim().is_empty() {
                    self.set_input(&text);
                }
                self.notice = Some(format!("Message not sent: {failure}"));
            }
            Pending::Stop(_) => self.notice = Some(format!("Stop failed: {failure}")),
            Pending::Respond(session, approval) => {
                self.responding.remove(&(session, approval));
                self.notice = Some(match failure {
                    IntentFailure::ApprovalResolved { state, .. } => {
                        format!("The approval was already answered ({state})")
                    }
                    other => format!("Answer not sent: {other}"),
                });
            }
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
            self.notice = Some(format!("The session could not be opened: {error}"));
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

    /// Submits `intent`, tracking `pending`; a failure becomes the notice.
    fn submit(&mut self, intent: Intent, pending: Pending) -> bool {
        let Some(sink) = &self.sink else { return false };
        match sink.submit(intent) {
            Ok(id) => {
                self.pending.insert(id, pending);
                while self.pending.len() > MAX_PENDING {
                    drop(self.pending.pop_first());
                }
                true
            }
            Err(error) => {
                self.notice = Some(error.to_string());
                false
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
            markdown: markdown.clone(),
            overrides: TurnOverrides::default(),
            delivery: Delivery::NextTurn,
        });
        if self.submit(intent, Pending::Send(session, markdown)) {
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
        self.submit(intent, Pending::Stop(session));
    }

    fn respond(&mut self, session: Q<SessionId>, approval: ApprovalId, decision: ApprovalDecision) {
        if self.responding.contains(&(session, approval)) {
            return;
        }
        let intent = Intent::Mutate(Mutation::RespondApproval {
            session,
            approval,
            decision,
            remember: None,
        });
        if self.submit(intent, Pending::Respond(session, approval)) {
            self.responding.insert((session, approval));
        }
    }

    /// Ends the runtime before the window closes; nothing is sent afterwards.
    pub(crate) fn shutdown(&mut self) -> Task<Message> {
        self.sink = None;
        match std::mem::replace(&mut self.link, Link::Down("closing".into())) {
            Link::Live(live) => Task::perform(live.shutdown(), |()| Message::Noop),
            other => {
                self.link = other;
                Task::none()
            }
        }
    }

    fn title(&self, session: Q<SessionId>) -> String {
        self.model
            .row(session)
            .map(|row| row.title.clone())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| "The session".into())
    }

    fn set_input(&mut self, text: &str) {
        self.input = text_editor::Content::with_text(text);
        self.input
            .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
    }
}
