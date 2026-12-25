//! Everything the app tells the user: events, one routing function, and the card lane.
use crate::prelude::*;

use std::sync::Arc;
use std::time::Instant;

use client_state::re_exports::SessionId;
use client_state::view::{NotifyKind, Q};
use iced::{Subscription, Task, window};

use crate::app::{App, Message};

#[cfg(test)]
pub(crate) use desktop::command as desktop_command;
#[cfg(test)]
pub(crate) use desktop::{Alert, Desk};
pub(crate) use event::{
    AppTrouble, Event, Hint, LocalOperation, MasterTrouble, UndoOffer, describe, desktop_text,
};
pub(crate) use feed::CardId;
#[cfg(test)]
pub(crate) use route::route;
pub(crate) use route::{Urgency, wants_desktop};
pub(crate) use viewer::{Place, Viewer, Window};

pub(super) use view::lane;

mod desktop;
mod event;
mod feed;
mod route;
mod unseen;
mod view;
mod viewer;

/// Colour vocabulary of a card or message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Severity {
    Info,
    Warning,
    Error,
}

/// Feedback events.
#[derive(Clone, Debug)]
pub(crate) enum FeedbackMsg {
    /// Removes a card.
    Dismiss(CardId),
    /// Runs a card's follow-up: open its session or retry.
    Act(CardId),
    /// Shows every card, or only the first few.
    Expand,
    /// The window gained or lost focus.
    Focus(Window),
    /// The timer for deadline generation `n` fired.
    Expired(u64),
    /// A desktop notification for a session was shown, with its id when known.
    Notified(Q<SessionId>, Option<u32>),
}

/// The card lane and the window focus it depends on.
#[derive(Debug)]
pub(crate) struct Feedback {
    feed: feed::Feed,
    window: Window,
    expanded: bool,
    /// Bumped whenever the deadline timer is replaced; older timers are ignored.
    generation: u64,
    scheduled: Option<Instant>,
    /// What the cards were last checked against.
    reconciled: Option<(Viewer, usize)>,
    /// Desktop alerts waiting to be sent, with their replace ids and rate limit.
    desktop: desktop::Desk,
    unseen: unseen::Unseen,
}

impl Default for Feedback {
    fn default() -> Self {
        Self {
            feed: feed::Feed::default(),
            window: Window::Focused,
            expanded: false,
            generation: 0,
            scheduled: None,
            reconciled: None,
            desktop: desktop::Desk::default(),
            unseen: unseen::Unseen::default(),
        }
    }
}

impl Feedback {
    /// Whether the window has focus, as last reported.
    pub(crate) fn focused(&self) -> bool {
        self.window == Window::Focused
    }

    pub(super) const fn window(&self) -> Window {
        self.window
    }

    /// Whether `session` finished a turn the user has not seen.
    pub(crate) fn is_unseen(&self, session: Q<SessionId>) -> bool {
        self.unseen.contains(session)
    }

    /// Drops the undo card.
    pub(crate) fn drop_undo(&mut self) {
        self.feed.drop_undo();
    }

    #[cfg(test)]
    pub(crate) const fn set_window(&mut self, window: Window) {
        self.window = window;
    }

    #[cfg(test)]
    pub(crate) const fn generation(&self) -> u64 {
        self.generation
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.feed.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.feed.len()
    }

    #[cfg(test)]
    pub(crate) fn clear(&mut self) {
        self.feed.clear();
    }

    #[cfg(test)]
    pub(crate) fn cards(&self) -> &[feed::Card] {
        self.feed.cards()
    }
}

/// Window focus changes.
pub(crate) fn focus_events() -> Subscription<Message> {
    iced::event::listen_with(|event, _, _| match event {
        iced::Event::Window(window::Event::Focused) => {
            Some(Message::Feedback(FeedbackMsg::Focus(Window::Focused)))
        }
        iced::Event::Window(window::Event::Unfocused) => {
            Some(Message::Feedback(FeedbackMsg::Focus(Window::Away)))
        }
        _ => None,
    })
}

impl App {
    /// Routes `event` to its surfaces; desktop alerts and timers go out in `feedback_sync`.
    pub(crate) fn report(&mut self, event: Event) {
        let viewer = self.viewer();
        let delivery = route::route(&event, &viewer, &self.model);
        if let Event::Local(local) = &event {
            tracing::warn!(source = %local.source, operation = ?local.operation, "desktop action failed");
        }
        if let Event::Attention(note) = &event
            && matches!(note.kind, NotifyKind::TurnFinished { .. })
        {
            self.feedback.unseen.mark(note.session, &viewer);
        }
        let settings = self.appearance.settings();
        if let Event::Attention(note) = &event
            && route::wants_desktop(delivery, settings.desktop, &viewer)
            && let Some(text) = desktop_text(note, &self.model)
        {
            let limited = !matches!(
                note.kind,
                NotifyKind::AwaitingApproval { .. }
                    | NotifyKind::AwaitingChoice { .. }
                    | NotifyKind::PlanReady { .. }
            );
            let alert = desktop::Alert {
                session: note.session,
                text,
                limited,
            };
            self.feedback.desktop.push(alert, Instant::now());
        }
        let route::Surface::Toast(urgency) = delivery.surface else {
            return;
        };
        self.feedback.feed.report(feed::Draft {
            lifetime: route::lifetime(&event, delivery, Instant::now()),
            place: route::place(&event),
            severity: delivery.tone,
            urgency,
            event,
        });
    }

    /// Applies a feedback message.
    pub(crate) fn feedback_update(&mut self, msg: FeedbackMsg) {
        match msg {
            FeedbackMsg::Dismiss(id) => {
                if let Some(card) = self.feedback.feed.dismiss(id)
                    && matches!(card.event, Event::Undo(_))
                {
                    self.undo = None;
                }
            }
            FeedbackMsg::Act(id) => self.act(id),
            FeedbackMsg::Expand => self.feedback.expanded = !self.feedback.expanded,
            FeedbackMsg::Focus(window) => self.feedback.window = window,
            FeedbackMsg::Notified(session, id) => self.feedback.desktop.remember(session, id),
            FeedbackMsg::Expired(generation) => {
                if generation == self.feedback.generation {
                    self.feedback.scheduled = None;
                    let now = Instant::now();
                    self.feedback.feed.expire(now);
                    self.undo_expire(now);
                }
            }
        }
    }

    fn act(&mut self, id: CardId) {
        let Some(card) = self.feedback.feed.get(id) else {
            return;
        };
        if let Event::Attention(note) = card.event.clone() {
            self.feedback.feed.dismiss(id);
            self.switch_to(note.session);
            self.open_active();
        }
    }

    /// Settles the cards after an update: drops seen or answered ones, sends desktop
    /// alerts, and keeps one timer on the earliest deadline.
    pub(crate) fn feedback_sync(&mut self) -> Task<Message> {
        let mut tasks = Vec::new();
        let viewer = self.viewer();
        let model = Arc::clone(&self.model);
        self.feedback
            .unseen
            .settle(&viewer, |session| model.row(session).is_some());
        for (alert, replace) in self.feedback.desktop.take() {
            tasks.push(desktop::send(alert, replace));
        }
        if self.feedback.feed.is_empty() {
            self.feedback.reconciled = None;
        } else {
            let state = (self.viewer(), Arc::as_ptr(&self.model).addr());
            if self.feedback.reconciled != Some(state) {
                self.feedback.feed.reconcile(&state.0, &self.model);
                self.feedback.reconciled = Some(state);
            }
        }
        let next = self.feedback.feed.next_deadline();
        if next != self.feedback.scheduled {
            self.feedback.scheduled = next;
            self.feedback.generation = self.feedback.generation.wrapping_add(1);
            if let Some(at) = next {
                let generation = self.feedback.generation;
                tasks.push(Task::perform(
                    async move { tokio::time::sleep_until(at.into()).await },
                    move |()| Message::Feedback(FeedbackMsg::Expired(generation)),
                ));
            }
        }
        Task::batch(tasks)
    }

    /// The text of the newest card.
    #[cfg(test)]
    pub(crate) fn latest_card_text(&self) -> Option<String> {
        let card = self.feedback.feed.latest()?;
        Some(crate::errors::wording_text(card.event.wording(&self.model)))
    }
}

#[cfg(test)]
mod tests;
